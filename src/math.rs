//! The OpenType MATH table: the constants, and the glyph-info tables.
//!
//! XeTeX turns the constants into font parameters at load time
//! (xetex.web:16792-16868), so a math font's \fontdimen 10 and up are the
//! table's values, and prelum-math reads the same numbers through
//! Metrics::mathsy_param.  The reader keeps the values in font units; the
//! caller scales them once, at the size the font is used at.
//!
//! Read: MathConstants (56 values), MathItalicsCorrectionInfo,
//! MathTopAccentAttachment and MathKernInfo.  MathVariants and the glyph
//! assemblies are not read yet; nothing in the engine asks for them.

use std::collections::BTreeMap;

use crate::sfnt::{i16_at, u16_at};
use crate::Error;

/// How many MathConstants fields there are (xetex.web:16460-16519).
pub(crate) const CONSTANT_COUNT: usize = 56;

/// The indices of the three percent-valued constants, which XeTeX does not
/// scale by the font size (XeTeXOTMath.cpp:60-66).
pub(crate) const PERCENT_CONSTANTS: [usize; 3] = [0, 1, 55];

/// The MATH table.
#[derive(Clone, Debug)]
pub(crate) struct Math {
    /// The constants in font units, in the table's order.
    pub constants: [i32; CONSTANT_COUNT],
    /// Italic correction per glyph, in font units.
    pub italics: BTreeMap<u16, i32>,
    /// Top accent attachment per glyph, in font units.
    pub top_accent: BTreeMap<u16, i32>,
    /// Math kern information per glyph.
    pub kern: BTreeMap<u16, KernInfo>,
}

/// One MathKern table: correction heights and the kerns at them.
#[derive(Clone, Debug, Default)]
#[allow(dead_code)] // parsed and exposed; prelum-math does not ask yet
pub(crate) struct KernTable {
    /// The heights the kern changes at, in font units.
    pub heights: Vec<i32>,
    /// The kerns, one more than the heights, in font units.
    pub values: Vec<i32>,
}

/// The four corners a glyph may be kerned at.
#[derive(Clone, Debug, Default)]
pub(crate) struct KernInfo {
    pub top_right: KernTable,
    pub top_left: KernTable,
    pub bottom_right: KernTable,
    pub bottom_left: KernTable,
}

impl Math {
    /// Read the table.  A malformed optional table is not an error for the
    /// font as a whole; the caller treats it as "no MATH".
    pub(crate) fn parse(table: &[u8]) -> Result<Math, Error> {
        let mc = usize::from(u16_at(table, 4)?);
        let gi = usize::from(u16_at(table, 6)?);

        // Two percentages are int16, the next two values are uint16, and the
        // rest are MathValueRecords: value int16, device offset uint16
        // (xetex.web:16419-16519, the same order HarfBuzz reads).
        let mut constants = [0i32; CONSTANT_COUNT];
        constants[0] = i32::from(i16_at(table, mc)?);
        constants[1] = i32::from(i16_at(table, mc + 2)?);
        constants[2] = i32::from(u16_at(table, mc + 4)?);
        constants[3] = i32::from(u16_at(table, mc + 6)?);
        for index in 4..CONSTANT_COUNT {
            *constants.get_mut(index).expect("in range") =
                i32::from(i16_at(table, mc + 8 + 4 * (index - 4))?);
        }

        let mut math = Math {
            constants,
            italics: BTreeMap::new(),
            top_accent: BTreeMap::new(),
            kern: BTreeMap::new(),
        };
        if gi != 0 {
            let italics = usize::from(u16_at(table, gi)?);
            let accent = usize::from(u16_at(table, gi + 2)?);
            let kern = usize::from(u16_at(table, gi + 6)?);
            if italics != 0 {
                math.italics = value_records(table, gi + italics)?;
            }
            if accent != 0 {
                math.top_accent = value_records(table, gi + accent)?;
            }
            if kern != 0 {
                math.kern = kern_records(table, gi + kern)?;
            }
        }
        Ok(math)
    }

    /// One constant, in font units.
    #[must_use]
    pub(crate) fn constant(&self, index: usize) -> Option<i32> {
        self.constants.get(index).copied()
    }

    /// The italic correction of a glyph, in font units.
    #[must_use]
    pub(crate) fn italic(&self, glyph: u16) -> Option<i32> {
        self.italics.get(&glyph).copied()
    }

    /// The top accent attachment of a glyph, in font units.
    #[must_use]
    #[allow(dead_code)] // parsed and exposed; prelum-math does not ask yet
    pub(crate) fn top_accent(&self, glyph: u16) -> Option<i32> {
        self.top_accent.get(&glyph).copied()
    }
}

/// A coverage table (formats 1 and 2) as the covered glyphs in index order.
fn coverage(table: &[u8], at: usize) -> Result<Vec<u16>, Error> {
    let format = u16_at(table, at)?;
    match format {
        1 => {
            let count = usize::from(u16_at(table, at + 2)?);
            let mut out = Vec::with_capacity(count);
            for index in 0..count {
                out.push(u16_at(table, at + 4 + 2 * index)?);
            }
            Ok(out)
        }
        2 => {
            let count = usize::from(u16_at(table, at + 2)?);
            let mut out = Vec::new();
            for index in 0..count {
                let range = at + 4 + 6 * index;
                let start = u16_at(table, range)?;
                let end = u16_at(table, range + 2)?;
                for glyph in start..=end {
                    out.push(glyph);
                }
            }
            Ok(out)
        }
        _ => Err(Error::Malformed("MATH coverage format")),
    }
}

/// A MathItalicsCorrectionInfo or MathTopAccentAttachment table: a coverage
/// and one MathValueRecord per covered glyph.
fn value_records(table: &[u8], at: usize) -> Result<BTreeMap<u16, i32>, Error> {
    let cov = usize::from(u16_at(table, at)?);
    let count = usize::from(u16_at(table, at + 2)?);
    let covered = coverage(table, at + cov)?;
    let mut out = BTreeMap::new();
    for index in 0..count.min(covered.len()) {
        let value = i32::from(i16_at(table, at + 4 + 4 * index)?);
        out.insert(covered[index], value);
    }
    Ok(out)
}

/// MathKernInfo: a coverage and four offsets per glyph.
fn kern_records(table: &[u8], at: usize) -> Result<BTreeMap<u16, KernInfo>, Error> {
    let cov = usize::from(u16_at(table, at)?);
    let count = usize::from(u16_at(table, at + 2)?);
    let covered = coverage(table, at + cov)?;
    let records = at + 4;
    let mut out = BTreeMap::new();
    for index in 0..count.min(covered.len()) {
        let record = records + 2 * index;
        let mut info = KernInfo::default();
        for (slot, field) in [
            (&mut info.top_right, 0),
            (&mut info.top_left, 2),
            (&mut info.bottom_right, 4),
            (&mut info.bottom_left, 6),
        ] {
            let offset = usize::from(u16_at(table, record + field)?);
            if offset != 0 {
                // HarfBuzz reads the four offsets from the record array, not
                // from the MathKernInfo table (hb-ot-math.cc).
                *slot = kern_table(table, records + offset)?;
            }
        }
        out.insert(covered[index], info);
    }
    Ok(out)
}

/// One MathKern table: a count, that many heights, then one more kern.
fn kern_table(table: &[u8], at: usize) -> Result<KernTable, Error> {
    let count = usize::from(u16_at(table, at)?);
    let mut heights = Vec::with_capacity(count);
    for index in 0..count {
        heights.push(i32::from(i16_at(table, at + 2 + 4 * index)?));
    }
    let mut values = Vec::with_capacity(count + 1);
    for index in 0..=count {
        values.push(i32::from(i16_at(table, at + 2 + 4 * (count + index))?));
    }
    Ok(KernTable { heights, values })
}
