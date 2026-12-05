//! An OpenType font used at one size, through the engine's metrics trait.
//!
//! The parsed [§Font§] is shared behind an [§Arc§], so cloning a font
//! identifier is a refcount.  Everything the engine reads is in scaled
//! points already: the conversion from font units happens here, once,
//! because it is the only step where a metric can drift.

use std::sync::Arc;

use prelum_font::{CharInfo, Metrics, Piece, Scaled, Tag, DESIGN_SIZE};

use crate::math::{CONSTANT_COUNT, PERCENT_CONSTANTS};
use crate::{Font, Segment};

/// An OpenType font used at one size.
#[derive(Clone, Debug)]
pub struct OtfFont {
    font: Arc<Font>,
    size: Scaled,
    design: Scaled,
    params: Vec<Scaled>,
}

impl OtfFont {
    /// Read a font and compute the metrics it is used at `size`.
    ///
    /// # Errors
    ///
    /// Fails when the file is not an sfnt or uses a structure the reader does
    /// not implement.
    pub fn parse(data: &[u8], size: Scaled) -> Result<OtfFont, crate::Error> {
        Ok(OtfFont::new(Arc::new(Font::parse(data)?), size))
    }

    /// Wrap an already parsed font, computing its scaled parameters.
    #[must_use]
    pub fn new(font: Arc<Font>, size: Scaled) -> OtfFont {
        let mut this = OtfFont {
            font,
            size,
            design: DESIGN_SIZE,
            params: Vec::new(),
        };
        this.params = this.build_params();
        this
    }

    /// The parsed font.
    #[must_use]
    pub fn font(&self) -> &Font {
        &self.font
    }

    /// The font program, as it was read.
    #[must_use]
    pub fn program(&self) -> &[u8] {
        self.font.program()
    }

    /// The size the font is used at, in scaled points.
    #[must_use]
    pub fn size_scaled(&self) -> Scaled {
        self.size
    }

    /// The glyph a Unicode scalar is, through the font's cmap.
    ///
    /// The one lookup that is not on [§Metrics§]: a TFM code is not a glyph
    /// id, so only the concrete OpenType type can answer it.
    #[must_use]
    pub fn glyph(&self, character: char) -> Option<u16> {
        self.font.glyph_id_for_char(character)
    }

    /// A glyph's advance, in scaled points.
    #[must_use]
    pub fn advance(&self, glyph: u16) -> Option<Scaled> {
        self.font.advance(glyph).map(|units| self.scale(units))
    }

    /// The box of a glyph, in font units: `(x_min, y_min, x_max, y_max)`.
    ///
    /// `None` is an empty glyph, such as a space, which has no ink and so no
    /// height or depth.  The bounds are of the outline's control points: the
    /// same box FreeType reports when it fits the curve exactly.
    fn bounds(&self, glyph: u16) -> Option<(i32, i32, i32, i32)> {
        let outline = self.font.outline_units(glyph).ok()??;
        let (mut x_min, mut y_min) = (i32::MAX, i32::MAX);
        let (mut x_max, mut y_max) = (i32::MIN, i32::MIN);
        let mut any = false;
        for segment in &outline.segments {
            match *segment {
                Segment::MoveTo(x, y) | Segment::LineTo(x, y) => {
                    any = true;
                    x_min = x_min.min(x);
                    y_min = y_min.min(y);
                    x_max = x_max.max(x);
                    y_max = y_max.max(y);
                }
                Segment::CurveTo(a, b, c, d, e, f) => {
                    for (x, y) in [(a, b), (c, d), (e, f)] {
                        any = true;
                        x_min = x_min.min(x);
                        y_min = y_min.min(y);
                        x_max = x_max.max(x);
                        y_max = y_max.max(y);
                    }
                }
                Segment::Close => {}
            }
        }
        any.then_some((x_min, y_min, x_max, y_max))
    }

    /// The metrics of a glyph id at the size the font is used at.
    #[must_use]
    pub fn glyph_info(&self, glyph: u16) -> Option<CharInfo> {
        let advance = self.font.advance(glyph)?;
        let (_x_min, y_min, x_max, y_max) = self.bounds(glyph).unwrap_or((0, 0, 0, 0));
        let width = self.scale(advance);
        let height = self.scale(y_max.max(0)).max(0);
        let depth = self.scale(-y_min.min(0));
        // A MATH font states the italic correction; the geometric
        // x_max - advance is only the fallback for a text font.
        let italic = self
            .font
            .math()
            .and_then(|math| math.italic(glyph))
            .map_or_else(|| (self.scale(x_max) - width).max(0), |units| self.scale(units));
        Some(CharInfo {
            width,
            height,
            depth,
            italic,
            tag: Tag::None,
            remainder: 0,
        })
    }

    /// One font unit count as scaled points.
    fn scale(&self, units: i32) -> Scaled {
        scale_units(units, self.size, self.font.units_per_em())
    }

    /// The eight parameters XeTeX synthesises for a native font
    /// (`load_native_font`, xetex.web:16843-16857).
    ///
    /// The MATH constants (`\fontdimen 10..`) wait for the MATH table, which
    /// is phase 3; `\fontdimen` reads the eight `Font.params` already holds.
    fn synthesised_params(&self) -> Vec<Scaled> {
        let space = self
            .font
            .glyph_id_for_char(' ')
            .and_then(|glyph| self.advance(glyph))
            .unwrap_or(0);
        let x_height = self
            .font
            .glyph_id_for_char('x')
            .and_then(|glyph| self.glyph_info(glyph))
            .map_or(0, |info| info.height);
        let cap_height = self
            .font
            .glyph_id_for_char('H')
            .and_then(|glyph| self.glyph_info(glyph))
            .map_or(0, |info| info.height);
        vec![
            0,          // slant
            space,      // space
            space / 2,  // space_stretch
            space / 3,  // space_shrink
            x_height,   // x_height
            self.size,  // quad
            space / 3,  // extra_space
            cap_height, // cap_height
        ]
    }

    /// The parameters a native font has: the eight above, and for a math
    /// font the MATH constants (xetex.web:16792-16868).
    ///
    /// Fontdimen 9 is the count, and 10 and up are the constants in the
    /// table's order.  So fontdimen 10 is scriptPercentScaleDown and
    /// fontdimen 22 is superscriptShiftUpCramped: the raw values, not the
    /// TeX-facing aliases mathsy_param answers.
    fn build_params(&self) -> Vec<Scaled> {
        let mut params = self.synthesised_params();
        if self.font.math().is_some() {
            params.push((9 + CONSTANT_COUNT) as Scaled);
            for index in 0..CONSTANT_COUNT {
                params.push(self.math_constant(index).unwrap_or(0));
            }
        }
        params
    }

    /// One MATH constant, scaled except the three percentages.
    fn math_constant(&self, index: usize) -> Option<Scaled> {
        let value = self.font.math()?.constant(index)?;
        if PERCENT_CONSTANTS.contains(&index) {
            Some(value)
        } else {
            Some(self.scale(value))
        }
    }

    /// The TeX-facing math-symbol parameter: XeTeX's get_native_mathsy_param
    /// (XeTeXOTMath.cpp:90-138).  The index is a TFM parameter index, so the
    /// fontdimen id is one more.
    fn mathsy_parameter(&self, index: usize) -> Option<Scaled> {
        if self.font.math().is_none() {
            return self.param(index);
        }
        let id = index + 1;
        match id {
            6 => return Some(self.size), // quad
            // delimitedSubFormulaMinHeight bounds 1.5em for delim2
            21 => {
                let delim1 = self.mathsy_parameter(19).unwrap_or(0);
                return Some((self.size + self.size / 2).min(delim1));
            }
            _ => {}
        }
        let constant = match id {
            5 => 6,        // x-height := accentBaseHeight
            8 => 33,       // num1
            9 => 32,       // num2
            10 => 22,      // num3 := stackTopShiftUp
            11 => 35,      // denom1
            12 => 34,      // denom2
            13 | 14 => 11, // sup1, sup2
            15 => 12,      // sup3 := superscriptShiftUpCramped
            16 | 17 => 8,  // sub1, sub2
            18 => 14,      // sup_drop := superscriptBaselineDropMax
            19 => 10,      // sub_drop := subscriptBaselineDropMin
            20 => 2,       // delim1 := delimitedSubFormulaMinHeight
            22 => 5,       // axis_height
            _ => return Some(0),
        };
        Some(self.math_constant(constant).unwrap_or(0))
    }

    /// The TeX-facing math-extension parameter: XeTeX's
    /// get_native_mathex_param (XeTeXOTMath.cpp:143-171).
    fn mathex_parameter(&self, index: usize) -> Option<Scaled> {
        if self.font.math().is_none() {
            return self.param(index);
        }
        if index == 5 {
            return Some(self.size); // quad
        }
        let constant = match index {
            7 => 38,  // default_rule_thickness := fractionRuleThickness
            8 => 18,  // big_op_spacing1 := upperLimitGapMin
            9 => 20,  // big_op_spacing2 := lowerLimitGapMin
            10 => 19, // big_op_spacing3 := upperLimitBaselineRiseMin
            11 => 21, // big_op_spacing4 := lowerLimitBaselineDropMin
            12 => 26, // big_op_spacing5 := stackGapMin
            _ => return Some(0),
        };
        Some(self.math_constant(constant).unwrap_or(0))
    }
}

impl PartialEq for OtfFont {
    /// Two uses of a font are equal when they are the same program at the
    /// same size.  `\ifx` on two font identifiers asks *which font*, not
    /// whether two copies of a file have equal bytes.
    fn eq(&self, other: &OtfFont) -> bool {
        Arc::ptr_eq(&self.font, &other.font) && self.size == other.size
    }
}

impl Eq for OtfFont {}

impl Metrics for OtfFont {
    fn char_exists(&self, code: u16) -> bool {
        usize::from(code) < self.font.len()
    }

    fn char_info(&self, code: u16) -> Option<CharInfo> {
        self.glyph_info(code)
    }

    fn param(&self, index: usize) -> Option<Scaled> {
        self.params.get(index).copied()
    }

    fn mathsy_param(&self, index: usize) -> Option<Scaled> {
        self.mathsy_parameter(index)
    }

    fn mathex_param(&self, index: usize) -> Option<Scaled> {
        self.mathex_parameter(index)
    }

    fn params(&self) -> Vec<Scaled> {
        self.params.clone()
    }

    fn design_size(&self) -> Scaled {
        self.design
    }

    fn size(&self) -> Scaled {
        self.size
    }

    fn units_per_em(&self) -> Scaled {
        self.font.units_per_em()
    }

    fn extensible(&self) -> &[[u8; 4]] {
        &[]
    }

    fn lig_kern_start(&self, _code: u16) -> Option<usize> {
        None
    }

    fn lig_kern(&self) -> &[prelum_font::LigKern] {
        &[]
    }

    fn kern(&self, _index: usize) -> Option<Scaled> {
        None
    }

    /// Before a shaper exists: one glyph per character, in logical order
    /// (docs/12 6.1).  A character the cmap does not map is
    /// [§Piece::Missing§].
    fn set_word(&self, chars: &[u32], _start_at_boundary: bool) -> Vec<Piece> {
        let mut out = Vec::with_capacity(chars.len());
        for &code in chars {
            let character = char::from_u32(code).unwrap_or('\u{FFFD}');
            match self
                .glyph(character)
                .and_then(|glyph| self.glyph_info(glyph).map(|info| (glyph, info)))
            {
                Some((glyph, info)) => out.push(Piece::Glyph {
                    ch: u32::from(glyph),
                    info,
                }),
                None => out.push(Piece::Missing(code)),
            }
        }
        out
    }
}

/// One font unit count as scaled points: `units * size / units_per_em`,
/// rounded to the nearest scaled point, halves away from zero.
///
/// This is the same conversion [§prelum_type1::Outline::at§] makes for an
/// outline, so a metric and the outline it belongs to cannot disagree.
pub fn scale_units(units: i32, size: Scaled, units_per_em: i32) -> Scaled {
    let em = i64::from(units_per_em);
    let product = i64::from(units) * i64::from(size);
    let rounded = if product >= 0 {
        (product + em / 2) / em
    } else {
        (product - em / 2) / em
    };
    rounded as Scaled
}
