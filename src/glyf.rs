//! The `glyf` outlines: quadratic contours, and composites of them.
//!
//! A simple glyph is a list of contours, each a run of points that ends where
//! the next begins.  A point is on the curve or off it: an off-curve point is
//! a control point, and two off-curve points in a row imply an on-curve point
//! halfway between them.  The format stores quadratics; the pen here draws
//! cubics, so each quadratic becomes the cubic that is the same curve.
//!
//! A composite glyph is a list of components: a glyph id, an offset or a pair
//! of points to match, and optionally a 2x2 matrix.  Point matching needs the
//! points drawn so far and is refused; an offset is what TeX's fonts use.

use crate::sfnt::{i16_at, u16_at, u32_at};
use crate::{Error, Outline, Segment};

/// How deeply a composite may be built from composites.
const MAX_DEPTH: u32 = 8;

/// The `glyf` table's glyph offsets, from `loca`.
#[derive(Clone, Debug)]
pub(crate) struct Glyf {
    offsets: Vec<u32>,
}

impl Glyf {
    /// Read `loca`, which says where each glyph starts.
    ///
    /// # Errors
    ///
    /// Fails when `loca` is too short or its offsets go backwards.
    pub(crate) fn parse(loca: &[u8], num_glyphs: u16, format: i16) -> Result<Glyf, Error> {
        let count = usize::from(num_glyphs) + 1;
        let mut offsets = Vec::with_capacity(count);
        if format == 0 {
            if loca.len() < count * 2 {
                return Err(Error::Malformed("short loca"));
            }
            for glyph in 0..count {
                offsets.push(u32::from(u16_at(loca, 2 * glyph)?) * 2);
            }
        } else {
            if loca.len() < count * 4 {
                return Err(Error::Malformed("short loca"));
            }
            for glyph in 0..count {
                offsets.push(u32_at(loca, 4 * glyph)?);
            }
        }
        if offsets.windows(2).any(|pair| pair[0] > pair[1]) {
            return Err(Error::Malformed("loca offsets go backwards"));
        }
        Ok(Glyf { offsets })
    }

    /// Draw one glyph.
    ///
    /// # Errors
    ///
    /// Fails when the glyph is malformed or a composite matches points instead
    /// of giving an offset.
    pub(crate) fn outline(&self, glyf: &[u8], glyph: u16) -> Result<Outline, Error> {
        self.compose(glyf, glyph, 0)
    }

    fn compose(&self, glyf: &[u8], glyph: u16, depth: u32) -> Result<Outline, Error> {
        if depth > MAX_DEPTH {
            return Err(Error::Unsupported("composite recursion"));
        }
        let at = usize::from(glyph);
        let start = usize::try_from(
            *self
                .offsets
                .get(at)
                .ok_or(Error::Malformed("glyph past loca"))?,
        )
        .map_err(|_| Error::Malformed("glyph offset"))?;
        let end = usize::try_from(
            *self
                .offsets
                .get(at + 1)
                .ok_or(Error::Malformed("glyph past loca"))?,
        )
        .map_err(|_| Error::Malformed("glyph offset"))?;
        if start == end {
            return Ok(Outline::default());
        }
        let data = glyf
            .get(start..end)
            .ok_or(Error::Malformed("glyph outside glyf"))?;
        let contours = i16_at(data, 0)?;
        if contours >= 0 {
            simple(data, usize::try_from(contours).expect("non-negative"))
        } else if contours == -1 {
            self.composite(data, glyf, depth)
        } else {
            Err(Error::Malformed("glyf numberOfContours"))
        }
    }

    fn composite(&self, data: &[u8], glyf: &[u8], depth: u32) -> Result<Outline, Error> {
        let mut segments = Vec::new();
        let mut at = 10;
        loop {
            let flags = u16_at(data, at)?;
            let component = u16_at(data, at + 2)?;
            at += 4;
            let (dx, dy) = if flags & 0x0001 != 0 {
                let dx = i16_at(data, at)?;
                let dy = i16_at(data, at + 2)?;
                at += 4;
                (dx, dy)
            } else {
                let dx = i8::from_be_bytes([*data.get(at).ok_or(Error::Malformed("composite"))?]);
                let dy =
                    i8::from_be_bytes([*data.get(at + 1).ok_or(Error::Malformed("composite"))?]);
                at += 2;
                (i16::from(dx), i16::from(dy))
            };
            if flags & 0x0002 == 0 {
                return Err(Error::Unsupported("point-matched composite"));
            }
            let matrix = if flags & 0x0008 != 0 {
                let scale = f2dot14(data, at)?;
                at += 2;
                (scale, 0.0, 0.0, scale)
            } else if flags & 0x0040 != 0 {
                let x = f2dot14(data, at)?;
                let y = f2dot14(data, at + 2)?;
                at += 4;
                (x, 0.0, 0.0, y)
            } else if flags & 0x0080 != 0 {
                let a = f2dot14(data, at)?;
                let b = f2dot14(data, at + 2)?;
                let c = f2dot14(data, at + 4)?;
                let d = f2dot14(data, at + 6)?;
                at += 8;
                (a, b, c, d)
            } else {
                (1.0, 0.0, 0.0, 1.0)
            };
            let outline = self.compose(glyf, component, depth + 1)?;
            for segment in outline.segments {
                segments.push(transform(segment, matrix, i32::from(dx), i32::from(dy)));
            }
            if flags & 0x0020 == 0 {
                break;
            }
        }
        Ok(Outline { segments, width: 0 })
    }
}

/// One point of a contour, in font units.
#[derive(Clone, Copy)]
struct Point {
    x: i32,
    y: i32,
    on: bool,
}

/// A simple glyph: the contours, in order.
fn simple(data: &[u8], contours: usize) -> Result<Outline, Error> {
    if contours == 0 {
        return Ok(Outline::default());
    }
    let mut ends = Vec::with_capacity(contours);
    for contour in 0..contours {
        ends.push(usize::from(u16_at(data, 10 + 2 * contour)?));
    }
    let instructions = usize::from(u16_at(data, 10 + 2 * contours)?);
    let mut at = 10 + 2 * contours + 2 + instructions;
    let count = ends.last().copied().unwrap_or(0) + 1;

    let mut flags = Vec::with_capacity(count);
    while flags.len() < count {
        let flag = *data
            .get(at)
            .ok_or(Error::Malformed("truncated glyf flags"))?;
        at += 1;
        flags.push(flag);
        if flag & 0x08 != 0 {
            let repeat = usize::from(
                *data
                    .get(at)
                    .ok_or(Error::Malformed("truncated glyf flags"))?,
            );
            at += 1;
            for _ in 0..repeat {
                flags.push(flag);
            }
        }
    }
    if flags.len() > count {
        return Err(Error::Malformed("glyf flags overrun"));
    }

    let mut xs = Vec::with_capacity(count);
    let mut x = 0i32;
    for flag in &flags {
        if flag & 0x02 != 0 {
            let value = i32::from(*data.get(at).ok_or(Error::Malformed("truncated glyf x"))?);
            at += 1;
            x += if flag & 0x10 != 0 { value } else { -value };
        } else if flag & 0x10 == 0 {
            x += i32::from(i16_at(data, at)?);
            at += 2;
        }
        xs.push(x);
    }

    let mut ys = Vec::with_capacity(count);
    let mut y = 0i32;
    for flag in &flags {
        if flag & 0x04 != 0 {
            let value = i32::from(*data.get(at).ok_or(Error::Malformed("truncated glyf y"))?);
            at += 1;
            y += if flag & 0x20 != 0 { value } else { -value };
        } else if flag & 0x20 == 0 {
            y += i32::from(i16_at(data, at)?);
            at += 2;
        }
        ys.push(y);
    }

    let points: Vec<Point> = flags
        .iter()
        .enumerate()
        .map(|(index, flag)| Point {
            x: xs[index],
            y: ys[index],
            on: flag & 0x01 != 0,
        })
        .collect();

    let mut segments = Vec::new();
    let mut first = 0;
    for end in ends {
        if end < first || end >= points.len() {
            return Err(Error::Malformed("glyf contour end"));
        }
        contour(&points[first..=end], &mut segments);
        first = end + 1;
    }
    Ok(Outline { segments, width: 0 })
}

/// One closed contour as segments, starting at a point that is on the curve.
fn contour(points: &[Point], segments: &mut Vec<Segment>) {
    let count = points.len();
    if count == 0 {
        return;
    }
    let (start, first, drawn) = if points[0].on {
        (points[0], 1, count - 1)
    } else if points[count - 1].on {
        (points[count - 1], 0, count - 1)
    } else {
        (midpoint(points[count - 1], points[0]), 0, count)
    };
    segments.push(Segment::MoveTo(start.x, start.y));
    let mut current = (start.x, start.y);
    let mut control: Option<Point> = None;
    for step in 0..drawn {
        let point = points[(first + step) % count];
        if point.on {
            if let Some(control) = control.take() {
                segments.push(quadratic(
                    current,
                    (control.x, control.y),
                    (point.x, point.y),
                ));
            } else {
                segments.push(Segment::LineTo(point.x, point.y));
            }
            current = (point.x, point.y);
        } else {
            if let Some(control) = control {
                let middle = midpoint(control, point);
                segments.push(quadratic(
                    current,
                    (control.x, control.y),
                    (middle.x, middle.y),
                ));
                current = (middle.x, middle.y);
            }
            control = Some(point);
        }
    }
    if let Some(control) = control {
        segments.push(quadratic(
            current,
            (control.x, control.y),
            (start.x, start.y),
        ));
    }
    segments.push(Segment::Close);
}

/// The cubic that is the same curve as a quadratic.
///
/// The two control points sit two thirds of the way from each end to the
/// quadratic's control point.
fn quadratic(current: (i32, i32), control: (i32, i32), end: (i32, i32)) -> Segment {
    let first = two_thirds(current, control);
    let second = two_thirds(end, control);
    Segment::CurveTo(first.0, first.1, second.0, second.1, end.0, end.1)
}

/// `from + 2/3 * (to - from)`, rounded to the nearest font unit.
fn two_thirds(from: (i32, i32), to: (i32, i32)) -> (i32, i32) {
    let x = f64::from(from.0) + 2.0 / 3.0 * (f64::from(to.0) - f64::from(from.0));
    let y = f64::from(from.1) + 2.0 / 3.0 * (f64::from(to.1) - f64::from(from.1));
    (round(x), round(y))
}

/// The point halfway between two points.
fn midpoint(a: Point, b: Point) -> Point {
    Point {
        x: round((f64::from(a.x) + f64::from(b.x)) / 2.0),
        y: round((f64::from(a.y) + f64::from(b.y)) / 2.0),
        on: true,
    }
}

/// A 2.14 fixed-point number, the format a composite's matrix uses.
fn f2dot14(data: &[u8], at: usize) -> Result<f64, Error> {
    Ok(f64::from(i16_at(data, at)?) / 16_384.0)
}

/// One segment through a composite's matrix and offset.
fn transform(segment: Segment, matrix: (f64, f64, f64, f64), dx: i32, dy: i32) -> Segment {
    let (a, b, c, d) = matrix;
    let point = |x: i32, y: i32| {
        let x = f64::from(x);
        let y = f64::from(y);
        (
            round(a * x + c * y + f64::from(dx)),
            round(b * x + d * y + f64::from(dy)),
        )
    };
    match segment {
        Segment::MoveTo(x, y) => {
            let (x, y) = point(x, y);
            Segment::MoveTo(x, y)
        }
        Segment::LineTo(x, y) => {
            let (x, y) = point(x, y);
            Segment::LineTo(x, y)
        }
        Segment::CurveTo(x1, y1, x2, y2, x3, y3) => {
            let (x1, y1) = point(x1, y1);
            let (x2, y2) = point(x2, y2);
            let (x3, y3) = point(x3, y3);
            Segment::CurveTo(x1, y1, x2, y2, x3, y3)
        }
        Segment::Close => Segment::Close,
    }
}

/// A coordinate rounded to the nearest font unit, halves away from zero.
fn round(value: f64) -> i32 {
    let rounded = value.round();
    if rounded > f64::from(i32::MAX) {
        i32::MAX
    } else if rounded < f64::from(i32::MIN) {
        i32::MIN
    } else {
        rounded as i32
    }
}
