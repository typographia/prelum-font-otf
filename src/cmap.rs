//! The `cmap`: which glyph a character is.
//!
//! The table is a list of subtables, each with a platform and an encoding.
//! The reader picks the most capable one: a full-range Unicode subtable
//! (platform 3 encoding 10, format 12), then a BMP one (3/1 or 0/*, format
//! 4), then whatever else is there.  A character no subtable covers has no
//! glyph, which is not an error: the character is simply not in the font.

use crate::sfnt::{i16_at, u16_at, u32_at};

/// The glyph a character maps to, if any subtable covers it.
pub(crate) fn lookup(cmap: &[u8], character: u32) -> Option<u16> {
    let count = usize::from(u16_at(cmap, 2).ok()?);
    let mut candidates = Vec::with_capacity(count);
    for index in 0..count {
        let at = 4 + 8 * index;
        let platform = u16_at(cmap, at).ok()?;
        let encoding = u16_at(cmap, at + 2).ok()?;
        let offset = usize::try_from(u32_at(cmap, at + 4).ok()?).ok()?;
        let score = match (platform, encoding) {
            (3, 10) => 5,
            (0, 4) | (0, 6) => 4,
            (3, 1) => 3,
            (0, 3) => 2,
            (0, 0) | (0, 1) | (0, 2) => 1,
            _ => 0,
        };
        if score > 0 {
            candidates.push((score, offset));
        }
    }
    candidates.sort_by_key(|candidate| core::cmp::Reverse(candidate.0));
    candidates
        .into_iter()
        .find_map(|(_, offset)| subtable(cmap, offset, character))
}

/// One subtable, in either format the reader implements.
fn subtable(cmap: &[u8], at: usize, character: u32) -> Option<u16> {
    match u16_at(cmap, at).ok()? {
        4 => format4(cmap, at, character),
        12 => format12(cmap, at, character),
        _ => None,
    }
}

/// A segmented BMP mapping: a delta or a glyph array per range.
fn format4(cmap: &[u8], at: usize, character: u32) -> Option<u16> {
    let character = u16::try_from(character).ok()?;
    let segments = usize::from(u16_at(cmap, at + 6).ok()?) / 2;
    let ends = at + 14;
    let starts = ends + 2 * segments + 2;
    let deltas = starts + 2 * segments;
    let ranges = deltas + 2 * segments;
    for segment in 0..segments {
        let end = u16_at(cmap, ends + 2 * segment).ok()?;
        if character > end {
            continue;
        }
        let start = u16_at(cmap, starts + 2 * segment).ok()?;
        if character < start {
            return None;
        }
        let delta = i16_at(cmap, deltas + 2 * segment).ok()?;
        let range = u16_at(cmap, ranges + 2 * segment).ok()?;
        if range == 0 {
            let glyph = character.wrapping_add(delta as u16);
            return (glyph != 0).then_some(glyph);
        }
        let address =
            ranges + 2 * segment + usize::from(range) + 2 * usize::from(character - start);
        let glyph = u16_at(cmap, address).ok()?;
        if glyph == 0 {
            return None;
        }
        return Some(glyph.wrapping_add(delta as u16));
    }
    None
}

/// Groups of consecutive characters.
fn format12(cmap: &[u8], at: usize, character: u32) -> Option<u16> {
    let groups = usize::try_from(u32_at(cmap, at + 12).ok()?).ok()?;
    for group in 0..groups {
        let entry = at + 16 + 12 * group;
        let start = u32_at(cmap, entry).ok()?;
        if character < start {
            return None;
        }
        let end = u32_at(cmap, entry + 4).ok()?;
        if character <= end {
            let glyph = u32_at(cmap, entry + 8).ok()? + (character - start);
            return u16::try_from(glyph).ok();
        }
    }
    None
}
