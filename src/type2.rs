//! The Type 2 charstring interpreter: the pen a CFF font draws with.
//!
//! A charstring is numbers and operators, like Type 1, but the coordinates
//! are relative, the operators are a smaller set, and there is no `hsbw`:
//! the first stack-clearing operator may carry a width before its own
//! operands.  The width is the one the program declares; the advance the
//! layout uses is `hmtx`'s.
//!
//! A contour has no `closepath`: a `moveto` closes the one before it and
//! `endchar` closes the last one.  The reader adds the [Segment::Close] the
//! caller expects.

use core::ops::Range;

use crate::{Error, Outline, Segment};

/// How deep a subroutine may call another.  Type 2 allows ten.
const MAX_DEPTH: u32 = 10;

/// The most operands a charstring may leave on the stack.
const MAX_STACK: usize = 96;

/// One Type 2 interpreter.
pub(crate) struct Machine<'a> {
    table: &'a [u8],
    global: &'a [Range<usize>],
    local: &'a [Range<usize>],
    default_width: i32,
    nominal_width: i32,
    stack: Vec<f64>,
    transient: [f64; 32],
    x: i32,
    y: i32,
    segments: Vec<Segment>,
    stems: usize,
    width: Option<i32>,
    open: bool,
    depth: u32,
    seed: u32,
}

impl<'a> Machine<'a> {
    pub(crate) fn new(
        table: &'a [u8],
        global: &'a [Range<usize>],
        local: &'a [Range<usize>],
        default_width: i32,
        nominal_width: i32,
    ) -> Machine<'a> {
        Machine {
            table,
            global,
            local,
            default_width,
            nominal_width,
            stack: Vec::new(),
            transient: [0.0; 32],
            x: 0,
            y: 0,
            segments: Vec::new(),
            stems: 0,
            width: None,
            open: false,
            depth: 0,
            seed: 1,
        }
    }

    /// Run a glyph's charstring.
    ///
    /// # Errors
    ///
    /// Fails when the program uses an operator the interpreter does not
    /// implement, or when it recurses too deeply.
    pub(crate) fn run(&mut self, program: &[u8]) -> Result<(), Error> {
        self.execute(program)?;
        self.close();
        Ok(())
    }

    /// The outline in font units.  The width is the one `hmtx` gives, which
    /// the caller fills in.
    pub(crate) fn into_outline(self) -> Outline {
        Outline {
            segments: self.segments,
            width: self.width.unwrap_or(self.default_width),
        }
    }

    fn execute(&mut self, program: &[u8]) -> Result<bool, Error> {
        if self.depth > MAX_DEPTH {
            return Err(Error::Unsupported("subroutine recursion"));
        }
        let mut at = 0;
        while at < program.len() {
            let byte = program[at];
            if byte >= 32 || byte == 28 {
                let (value, next) = number(program, at)?;
                self.push(value)?;
                at = next;
                continue;
            }
            at += 1;
            match byte {
                1 | 3 | 18 | 23 => self.stems(),
                19 | 20 => at = self.mask(program, at)?,
                21 => {
                    let args = self.take(2, 3)?;
                    self.move_by(args[0], args[1]);
                }
                22 => {
                    let args = self.take(1, 2)?;
                    self.move_by(args[0], 0.0);
                }
                4 => {
                    let args = self.take(1, 2)?;
                    self.move_by(0.0, args[0]);
                }
                5 => {
                    let args = self.take_all();
                    self.lines(&args);
                }
                6 => {
                    let args = self.take_all();
                    self.alternating(&args, true);
                }
                7 => {
                    let args = self.take_all();
                    self.alternating(&args, false);
                }
                8 => {
                    let args = self.take_all();
                    self.curves(&args);
                }
                24 => {
                    let args = self.take_all();
                    self.curves_then_line(&args);
                }
                25 => {
                    let args = self.take_all();
                    self.lines_then_curve(&args);
                }
                26 => {
                    let args = self.take_all();
                    self.vvcurves(&args);
                }
                27 => {
                    let args = self.take_all();
                    self.hhcurves(&args);
                }
                30 => {
                    let args = self.take_all();
                    self.alternate_curves(&args, false);
                }
                31 => {
                    let args = self.take_all();
                    self.alternate_curves(&args, true);
                }
                10 => {
                    let index = self.pop_index(self.local.len())?;
                    self.call(true, index)?;
                }
                29 => {
                    let index = self.pop_index(self.global.len())?;
                    self.call(false, index)?;
                }
                11 => return Ok(false),
                14 => {
                    self.endchar();
                    return Ok(true);
                }
                12 => {
                    let second = *program
                        .get(at)
                        .ok_or(Error::Malformed("truncated charstring operator"))?;
                    at += 1;
                    self.escape(second)?;
                }
                _ => return Err(Error::Unsupported("Type 2 operator")),
            }
        }
        Ok(false)
    }

    // ------------------------------------------------------------
    // The pen
    // ------------------------------------------------------------

    fn move_by(&mut self, dx: f64, dy: f64) {
        self.close();
        self.step(dx, dy);
        self.segments.push(Segment::MoveTo(self.x, self.y));
        self.open = true;
    }

    fn close(&mut self) {
        if self.open {
            self.segments.push(Segment::Close);
            self.open = false;
        }
    }

    fn step(&mut self, dx: f64, dy: f64) {
        self.x = self.x.saturating_add(round(dx));
        self.y = self.y.saturating_add(round(dy));
    }

    fn line_to(&mut self, dx: f64, dy: f64) {
        self.step(dx, dy);
        self.segments.push(Segment::LineTo(self.x, self.y));
    }

    /// A cubic from three relative points: two control points and the end.
    fn curve_to(&mut self, dx1: f64, dy1: f64, dx2: f64, dy2: f64, dx3: f64, dy3: f64) {
        let x1 = self.x.saturating_add(round(dx1));
        let y1 = self.y.saturating_add(round(dy1));
        let x2 = x1.saturating_add(round(dx2));
        let y2 = y1.saturating_add(round(dy2));
        let x3 = x2.saturating_add(round(dx3));
        let y3 = y2.saturating_add(round(dy3));
        self.segments.push(Segment::CurveTo(x1, y1, x2, y2, x3, y3));
        self.x = x3;
        self.y = y3;
    }

    fn lines(&mut self, args: &[f64]) {
        for pair in args.chunks_exact(2) {
            self.line_to(pair[0], pair[1]);
        }
    }

    /// `hlineto` and `vlineto`: one number per axis, alternating.
    fn alternating(&mut self, args: &[f64], horizontal: bool) {
        let mut horizontal = horizontal;
        for value in args {
            if horizontal {
                self.line_to(*value, 0.0);
            } else {
                self.line_to(0.0, *value);
            }
            horizontal = !horizontal;
        }
    }

    fn curves(&mut self, args: &[f64]) {
        for curve in args.chunks_exact(6) {
            self.curve_to(curve[0], curve[1], curve[2], curve[3], curve[4], curve[5]);
        }
    }

    fn curves_then_line(&mut self, args: &[f64]) {
        if args.len() < 8 {
            return;
        }
        for curve in args[..args.len() - 2].chunks_exact(6) {
            self.curve_to(curve[0], curve[1], curve[2], curve[3], curve[4], curve[5]);
        }
        self.line_to(args[args.len() - 2], args[args.len() - 1]);
    }

    fn lines_then_curve(&mut self, args: &[f64]) {
        if args.len() < 8 {
            return;
        }
        for line in args[..args.len() - 6].chunks_exact(2) {
            self.line_to(line[0], line[1]);
        }
        let curve = &args[args.len() - 6..];
        self.curve_to(curve[0], curve[1], curve[2], curve[3], curve[4], curve[5]);
    }

    /// `hhcurveto`: the first control point is horizontal, and an odd leading
    /// argument is its vertical offset.
    fn hhcurves(&mut self, args: &[f64]) {
        let (mut dy1, rest) = if args.len() % 2 == 1 {
            (args[0], &args[1..])
        } else {
            (0.0, args)
        };
        for curve in rest.chunks_exact(4) {
            self.curve_to(curve[0], dy1, curve[1], curve[2], curve[3], 0.0);
            dy1 = 0.0;
        }
    }

    /// `vvcurveto`: the first control point is vertical.
    fn vvcurves(&mut self, args: &[f64]) {
        let (mut dx1, rest) = if args.len() % 2 == 1 {
            (args[0], &args[1..])
        } else {
            (0.0, args)
        };
        for curve in rest.chunks_exact(4) {
            self.curve_to(dx1, curve[0], curve[1], curve[2], 0.0, curve[3]);
            dx1 = 0.0;
        }
    }

    /// `hvcurveto` and `vhcurveto`: curves that alternate their first tangent
    /// between horizontal and vertical, with a final tangent that may be the
    /// other axis.
    fn alternate_curves(&mut self, args: &[f64], horizontal: bool) {
        let mut rest = args;
        let mut horizontal = horizontal;
        while !rest.is_empty() {
            rest = if horizontal {
                self.half_curve(rest, true)
            } else {
                self.half_curve(rest, false)
            };
            horizontal = !horizontal;
        }
    }

    /// One curve of `hvcurveto`/`vhcurveto`, and what is left.
    fn half_curve<'b>(&mut self, args: &'b [f64], horizontal: bool) -> &'b [f64] {
        if args.len() < 4 {
            return &[];
        }
        let (a, b, c, d) = (args[0], args[1], args[2], args[3]);
        let rest = &args[4..];
        let (end_x, end_y) = if rest.len() == 1 {
            if horizontal {
                (rest[0], d)
            } else {
                (d, rest[0])
            }
        } else if horizontal {
            (0.0, d)
        } else {
            (d, 0.0)
        };
        if horizontal {
            self.curve_to(a, 0.0, b, c, end_x, end_y);
        } else {
            self.curve_to(0.0, a, b, c, end_x, end_y);
        }
        if rest.len() == 1 {
            &[]
        } else {
            rest
        }
    }

    fn escape(&mut self, operator: u8) -> Result<(), Error> {
        match operator {
            3 => self.logic(|a, b| a != 0.0 && b != 0.0),
            4 => self.logic(|a, b| a != 0.0 || b != 0.0),
            5 => self.unary(|a| boolean(a == 0.0)),
            9 => self.unary(f64::abs),
            10 => self.binary(|a, b| a + b),
            11 => self.binary(|a, b| a - b),
            12 => {
                let denominator = self.pop()?;
                let numerator = self.pop()?;
                if denominator == 0.0 {
                    return Err(Error::Malformed("division by zero"));
                }
                self.push(numerator / denominator)?;
            }
            14 => self.unary(|a| -a),
            15 => self.logic(|a, b| (a - b).abs() < f64::EPSILON),
            18 => {
                self.pop()?;
            }
            20 => {
                let index = self.pop()? as i32 & 31;
                let value = self.pop()?;
                self.transient[index as usize] = value;
            }
            21 => {
                let index = self.pop()? as i32 & 31;
                self.push(self.transient[index as usize])?;
            }
            22 => {
                let v2 = self.pop()?;
                let v1 = self.pop()?;
                let s2 = self.pop()?;
                let s1 = self.pop()?;
                self.push(if v1 <= v2 { s1 } else { s2 })?;
            }
            23 => {
                self.seed = self.seed.wrapping_mul(1_103_515_245).wrapping_add(12_345);
                let value = f64::from(self.seed >> 8) / f64::from(1u32 << 24);
                self.push(value)?;
            }
            24 => self.binary(|a, b| a * b),
            26 => self.unary(f64::sqrt),
            27 => {
                let value = self.pop()?;
                self.push(value)?;
                self.push(value)?;
            }
            28 => {
                let a = self.pop()?;
                let b = self.pop()?;
                self.push(a)?;
                self.push(b)?;
            }
            29 => {
                let index = self.pop()? as usize;
                let at = self.stack.len().saturating_sub(index + 1);
                let value = *self
                    .stack
                    .get(at)
                    .ok_or(Error::Malformed("index out of range"))?;
                self.push(value)?;
            }
            30 => {
                let shift = self.pop()? as i32;
                let count = self.pop()? as usize;
                self.roll(count, shift);
            }
            34 => {
                let args = self.take_all();
                if args.len() >= 7 {
                    let (dx1, dx2, dy2, dx3, dx4, dx5, dx6) = (
                        args[0], args[1], args[2], args[3], args[4], args[5], args[6],
                    );
                    self.curve_to(dx1, 0.0, dx2, dy2, dx3, 0.0);
                    self.curve_to(dx4, 0.0, dx5, -dy2, dx6, 0.0);
                }
            }
            35 => {
                let args = self.take_all();
                if args.len() >= 13 {
                    self.curve_to(args[0], args[1], args[2], args[3], args[4], args[5]);
                    self.curve_to(args[6], args[7], args[8], args[9], args[10], args[11]);
                }
            }
            36 => {
                let args = self.take_all();
                if args.len() >= 9 {
                    let dy6 = -(args[1] + args[3] + args[7]);
                    self.curve_to(args[0], args[1], args[2], args[3], args[4], 0.0);
                    self.curve_to(args[5], 0.0, args[6], args[7], args[8], dy6);
                }
            }
            37 => {
                let args = self.take_all();
                if args.len() >= 11 {
                    let dx = args[0] + args[2] + args[4] + args[6] + args[8];
                    let dy = args[1] + args[3] + args[5] + args[7] + args[9];
                    let (dx6, dy6) = if dx.abs() > dy.abs() {
                        (args[10], -dy)
                    } else {
                        (-dx, args[10])
                    };
                    self.curve_to(args[0], args[1], args[2], args[3], args[4], args[5]);
                    self.curve_to(args[6], args[7], args[8], args[9], dx6, dy6);
                }
            }
            _ => return Err(Error::Unsupported("Type 2 escaped operator")),
        }
        Ok(())
    }

    fn roll(&mut self, count: usize, shift: i32) {
        let count = count.min(self.stack.len());
        if count == 0 {
            return;
        }
        let start = self.stack.len() - count;
        let shift = shift.rem_euclid(count as i32) as usize;
        self.stack[start..].rotate_right(shift);
    }

    fn unary(&mut self, op: impl Fn(f64) -> f64) {
        if let Some(value) = self.stack.pop() {
            self.stack.push(op(value));
        }
    }

    fn binary(&mut self, op: impl Fn(f64, f64) -> f64) {
        if self.stack.len() >= 2 {
            let b = self.stack.pop().expect("two operands");
            let a = self.stack.pop().expect("two operands");
            self.stack.push(op(a, b));
        }
    }

    fn logic(&mut self, op: impl Fn(f64, f64) -> bool) {
        self.binary(|a, b| boolean(op(a, b)));
    }

    // ------------------------------------------------------------
    // Stems, hints and widths
    // ------------------------------------------------------------

    fn stems(&mut self) {
        if self.stack.len() % 2 == 1 && self.width.is_none() {
            let width = self.stack.remove(0);
            self.width = Some(self.width_of(width));
        }
        self.stems += self.stack.len() / 2;
        self.stack.clear();
    }

    fn mask(&mut self, program: &[u8], mut at: usize) -> Result<usize, Error> {
        if self.stack.len() % 2 == 1 && self.width.is_none() {
            let width = self.stack.remove(0);
            self.width = Some(self.width_of(width));
        }
        self.stems += self.stack.len() / 2;
        self.stack.clear();
        let bytes = self.stems.div_ceil(8);
        at = at
            .checked_add(bytes)
            .ok_or(Error::Malformed("truncated hint mask"))?;
        if at > program.len() {
            return Err(Error::Malformed("truncated hint mask"));
        }
        Ok(at)
    }

    fn endchar(&mut self) {
        if self.width.is_none() && (self.stack.len() == 1 || self.stack.len() == 5) {
            let width = self.stack.remove(0);
            self.width = Some(self.width_of(width));
        }
        self.stack.clear();
        self.close();
    }

    fn width_of(&self, value: f64) -> i32 {
        self.nominal_width.saturating_add(round(value))
    }

    // ------------------------------------------------------------
    // The stack
    // ------------------------------------------------------------

    fn push(&mut self, value: f64) -> Result<(), Error> {
        if self.stack.len() >= MAX_STACK {
            return Err(Error::Malformed("operand stack overflow"));
        }
        self.stack.push(value);
        Ok(())
    }

    fn pop(&mut self) -> Result<f64, Error> {
        self.stack
            .pop()
            .ok_or(Error::Malformed("operand stack underflow"))
    }

    /// The operands of an operator that expects `least`, or `least + 1` when
    /// the extra one is the width.
    fn take(&mut self, least: usize, with_width: usize) -> Result<Vec<f64>, Error> {
        if self.stack.len() == with_width && self.width.is_none() {
            let width = self.stack.remove(0);
            self.width = Some(self.width_of(width));
        }
        if self.stack.len() < least {
            return Err(Error::Malformed("operand stack underflow"));
        }
        Ok(self.take_all())
    }

    fn take_all(&mut self) -> Vec<f64> {
        core::mem::take(&mut self.stack)
    }

    fn pop_index(&mut self, count: usize) -> Result<usize, Error> {
        let index = self.pop()? as i32;
        let bias = match count {
            0..=1239 => 107,
            1240..=33_899 => 1131,
            _ => 32_768,
        };
        let target = index + bias;
        usize::try_from(target).map_err(|_| Error::Malformed("subroutine index"))
    }

    fn call(&mut self, local: bool, index: usize) -> Result<(), Error> {
        let range = {
            let subrs = if local { &self.local } else { &self.global };
            subrs
                .get(index)
                .ok_or(Error::Malformed("subroutine index out of range"))?
                .clone()
        };
        let program = self
            .table
            .get(range)
            .ok_or(Error::Malformed("subroutine outside the table"))?
            .to_vec();
        self.depth += 1;
        let ended = self.execute(&program);
        self.depth -= 1;
        ended.map(|_| ())
    }
}

/// A Type 2 number, and the offset after it.
pub(crate) fn number(program: &[u8], at: usize) -> Result<(f64, usize), Error> {
    let byte = *program
        .get(at)
        .ok_or(Error::Malformed("truncated charstring number"))?;
    match byte {
        32..=246 => Ok((f64::from(byte) - 139.0, at + 1)),
        247..=250 => {
            let next = f64::from(
                *program
                    .get(at + 1)
                    .ok_or(Error::Malformed("truncated charstring number"))?,
            );
            Ok(((f64::from(byte) - 247.0) * 256.0 + next + 108.0, at + 2))
        }
        251..=254 => {
            let next = f64::from(
                *program
                    .get(at + 1)
                    .ok_or(Error::Malformed("truncated charstring number"))?,
            );
            Ok((-(f64::from(byte) - 251.0) * 256.0 - next - 108.0, at + 2))
        }
        28 => {
            let bytes = program
                .get(at + 1..at + 3)
                .ok_or(Error::Malformed("truncated charstring number"))?;
            Ok((f64::from(i16::from_be_bytes([bytes[0], bytes[1]])), at + 3))
        }
        29 => {
            let bytes = program
                .get(at + 1..at + 5)
                .ok_or(Error::Malformed("truncated charstring number"))?;
            Ok((
                f64::from(i32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]])),
                at + 5,
            ))
        }
        255 => {
            let bytes = program
                .get(at + 1..at + 5)
                .ok_or(Error::Malformed("truncated charstring number"))?;
            let value = i32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
            Ok((f64::from(value) / 65_536.0, at + 5))
        }
        30 => real(program, at + 1),
        _ => Err(Error::Unsupported("charstring number")),
    }
}

/// A DICT real number: nibbles up to the end marker.
fn real(program: &[u8], at: usize) -> Result<(f64, usize), Error> {
    let mut text = String::new();
    let mut at = at;
    loop {
        let byte = *program
            .get(at)
            .ok_or(Error::Malformed("truncated real number"))?;
        at += 1;
        for nibble in [byte >> 4, byte & 0x0F] {
            match nibble {
                0..=9 => text.push(char::from(b'0' + nibble)),
                0xA => text.push('.'),
                0xB => text.push('E'),
                0xC => text.push_str("E-"),
                0xE => text.push('-'),
                0xF => {
                    return text
                        .parse()
                        .map(|value| (value, at))
                        .map_err(|_| Error::Malformed("real number"));
                }
                _ => return Err(Error::Malformed("real number")),
            }
        }
    }
}

/// A truth value as a number, which is what the arithmetic operators expect.
fn boolean(value: bool) -> f64 {
    if value {
        1.0
    } else {
        0.0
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
