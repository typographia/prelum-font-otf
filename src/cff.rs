//! The CFF container: the charstrings, the charset and the private dictionary.
//!
//! A CFF font is a header and four INDEXes (names, the Top DICT, the strings,
//! the global subroutines), then the charstrings and whatever the Top DICT
//! points at.  An INDEX is a count, an offset size, one offset per item and
//! the items; a DICT is the same stack language as a charstring but with
//! dictionary operators.
//!
//! The charset is what names the glyphs.  It maps a glyph id to a string id,
//! and a string id is either one of the 391 standard strings or an entry in
//! the font's String INDEX.  A CID-keyed font has no names at all, only CIDs;
//! its shapes still draw, but no code can name a glyph.

use core::ops::Range;

use crate::names::CFF_STRINGS;
use crate::sfnt::u16_at;
use crate::type2;
use crate::{Error, Outline};

/// A CFF font program.
#[derive(Clone, Debug)]
pub(crate) struct Cff {
    charstrings: Vec<Range<usize>>,
    global_subrs: Vec<Range<usize>>,
    local_subrs: Vec<Range<usize>>,
    default_width: i32,
    nominal_width: i32,
    names: Vec<Option<Box<[u8]>>>,
}

impl Cff {
    /// Read the tables of a `CFF ` program.
    ///
    /// # Errors
    ///
    /// Fails when a structure is missing, or when the font uses a structure
    /// the reader does not implement (CFF2, a CID-keyed charset, an expert
    /// charset).
    pub(crate) fn parse(table: &[u8]) -> Result<Cff, Error> {
        let major = *table.first().ok_or(Error::Malformed("truncated CFF"))?;
        if major != 1 {
            return Err(Error::Unsupported("CFF2"));
        }
        let header_size = usize::from(*table.get(2).ok_or(Error::Malformed("truncated CFF"))?);
        let mut at = header_size;

        let (_, end) = index(table, at)?;
        at = end;
        let (top, end) = index(table, at)?;
        at = end;
        let (strings, end) = index(table, at)?;
        at = end;
        let (global_subrs, _) = index(table, at)?;

        let top_dict = dict(
            table,
            top.first()
                .ok_or(Error::Malformed("empty Top DICT"))?
                .clone(),
        )?;

        let charstrings_offset =
            number(&top_dict, 17).ok_or(Error::Malformed("CFF CharStrings"))?;
        let (charstrings, _) = index(table, charstrings_offset)?;

        let charset_offset = number(&top_dict, 15).unwrap_or(0);
        let cid_keyed = top_dict.iter().any(|(operator, _)| *operator == 0x0C1E);
        let names = if cid_keyed {
            vec![None; charstrings.len()]
        } else {
            charset(table, charset_offset, charstrings.len(), &strings)?
        };

        let (local_subrs, default_width, nominal_width) = match private(table, &top_dict)? {
            Some((range, offset)) => {
                let dict = dict(table, range)?;
                let subrs = match number(&dict, 19) {
                    Some(relative) => index(table, offset + relative)?.0,
                    None => Vec::new(),
                };
                let default_width = number(&dict, 20).map_or(0, |value| value as i32);
                let nominal_width = number(&dict, 21).map_or(0, |value| value as i32);
                (subrs, default_width, nominal_width)
            }
            None => (Vec::new(), 0, 0),
        };

        Ok(Cff {
            charstrings,
            global_subrs,
            local_subrs,
            default_width,
            nominal_width,
            names,
        })
    }

    /// Whether the charset names the glyphs.
    pub(crate) fn has_names(&self) -> bool {
        self.names.iter().any(Option::is_some)
    }

    /// The glyph names by id.
    pub(crate) fn names(&self) -> &[Option<Box<[u8]>>] {
        &self.names
    }

    /// Draw one glyph.
    ///
    /// # Errors
    ///
    /// Fails when the charstring uses an operator the interpreter does not
    /// implement.
    pub(crate) fn outline(&self, table: &[u8], glyph: u16) -> Result<Outline, Error> {
        let range = self
            .charstrings
            .get(usize::from(glyph))
            .ok_or(Error::Malformed("CFF charstring"))?;
        let program = table
            .get(range.clone())
            .ok_or(Error::Malformed("charstring outside the table"))?;
        let mut machine = type2::Machine::new(
            table,
            &self.global_subrs,
            &self.local_subrs,
            self.default_width,
            self.nominal_width,
        );
        machine.run(program)?;
        Ok(machine.into_outline())
    }
}

/// One operand of a DICT operator that is a single number.
fn number(dict: &[(u16, Vec<f64>)], operator: u16) -> Option<usize> {
    let operands = &dict
        .iter()
        .find(|(op, _)| *op == operator)
        .map(|(_, operands)| operands)?;
    operands.last().map(|value| *value as usize)
}

/// The Private DICT's range and its offset from the start of the table.
fn private(table: &[u8], top: &[(u16, Vec<f64>)]) -> Result<Option<(Range<usize>, usize)>, Error> {
    let Some((_, operands)) = top.iter().find(|(operator, _)| *operator == 18) else {
        return Ok(None);
    };
    if operands.len() < 2 {
        return Err(Error::Malformed("CFF Private"));
    }
    let size = operands[0] as usize;
    let offset = operands[1] as usize;
    let end = offset
        .checked_add(size)
        .ok_or(Error::Malformed("CFF Private"))?;
    if end > table.len() {
        return Err(Error::Malformed("CFF Private"));
    }
    Ok(Some((offset..end, offset)))
}

/// An INDEX: the ranges of its items, and where it ends.
fn index(table: &[u8], at: usize) -> Result<(Vec<Range<usize>>, usize), Error> {
    let count = usize::from(u16_at(table, at)?);
    if count == 0 {
        return Ok((Vec::new(), at + 2));
    }
    let off_size = usize::from(*table.get(at + 2).ok_or(Error::Malformed("CFF INDEX"))?);
    if !(1..=4).contains(&off_size) {
        return Err(Error::Malformed("CFF INDEX offSize"));
    }
    let offsets_at = at + 3;
    let data_at = offsets_at
        .checked_add((count + 1) * off_size)
        .ok_or(Error::Malformed("CFF INDEX"))?;
    let mut offsets = Vec::with_capacity(count + 1);
    for item in 0..=count {
        let bytes = table
            .get(offsets_at + item * off_size..offsets_at + (item + 1) * off_size)
            .ok_or(Error::Malformed("truncated CFF INDEX"))?;
        let mut value = 0usize;
        for byte in bytes {
            value = (value << 8) | usize::from(*byte);
        }
        offsets.push(value);
    }
    if offsets[0] != 1 || offsets.windows(2).any(|pair| pair[0] > pair[1]) {
        return Err(Error::Malformed("CFF INDEX offsets"));
    }
    let end = data_at
        .checked_add(offsets[count] - 1)
        .ok_or(Error::Malformed("CFF INDEX"))?;
    if end > table.len() {
        return Err(Error::Malformed("CFF INDEX outside the table"));
    }
    let ranges = (0..count)
        .map(|item| data_at + offsets[item] - 1..data_at + offsets[item + 1] - 1)
        .collect();
    Ok((ranges, end))
}

/// A DICT: operands then an operator, repeated.
fn dict(table: &[u8], range: Range<usize>) -> Result<Vec<(u16, Vec<f64>)>, Error> {
    let mut entries = Vec::new();
    let mut operands = Vec::new();
    let mut at = range.start;
    while at < range.end {
        let byte = *table
            .get(at)
            .ok_or(Error::Malformed("truncated CFF DICT"))?;
        if byte >= 32 || matches!(byte, 28..=30) {
            let (value, next) = type2::number(table, at)?;
            if next > range.end {
                return Err(Error::Malformed("CFF DICT operand"));
            }
            operands.push(value);
            at = next;
        } else if byte == 12 {
            let second = *table
                .get(at + 1)
                .ok_or(Error::Malformed("truncated CFF DICT operator"))?;
            entries.push((0x0C00 | u16::from(second), core::mem::take(&mut operands)));
            at += 2;
        } else {
            entries.push((u16::from(byte), core::mem::take(&mut operands)));
            at += 1;
        }
    }
    Ok(entries)
}

/// The glyph names the charset gives, by glyph id.
fn charset(
    table: &[u8],
    at: usize,
    count: usize,
    strings: &[Range<usize>],
) -> Result<Vec<Option<Box<[u8]>>>, Error> {
    let mut names = Vec::with_capacity(count);
    names.push(Some(b".notdef".to_vec().into_boxed_slice()));
    if count <= 1 {
        return Ok(names);
    }
    if at == 0 {
        // The ISOAdobe charset: glyph i is standard string i.
        names.extend((1..count).map(|sid| CFF_STRINGS.get(sid).map(|name| (*name).into())));
        return Ok(names);
    }
    if at == 1 || at == 2 {
        return Err(Error::Unsupported("expert charset"));
    }
    let format = *table.get(at).ok_or(Error::Malformed("CFF charset"))?;
    let mut cursor = at + 1;
    match format {
        0 => {
            while names.len() < count {
                let sid = u16_at(table, cursor)?;
                names.push(string(table, strings, sid));
                cursor += 2;
            }
        }
        1 | 2 => {
            let wide = format == 2;
            while names.len() < count {
                let first = u16_at(table, cursor)?;
                cursor += 2;
                let left = if wide {
                    let value = u16_at(table, cursor)?;
                    cursor += 2;
                    usize::from(value)
                } else {
                    let value = *table.get(cursor).ok_or(Error::Malformed("CFF charset"))?;
                    cursor += 1;
                    usize::from(value)
                };
                for offset in 0..=left {
                    if names.len() >= count {
                        break;
                    }
                    names.push(string(
                        table,
                        strings,
                        first.saturating_add(u16::try_from(offset).unwrap_or(u16::MAX)),
                    ));
                }
            }
        }
        _ => return Err(Error::Malformed("CFF charset format")),
    }
    Ok(names)
}

/// One string id: a standard string, or the font's String INDEX.
fn string(table: &[u8], strings: &[Range<usize>], sid: u16) -> Option<Box<[u8]>> {
    let sid = usize::from(sid);
    if sid < CFF_STRINGS.len() {
        Some(CFF_STRINGS[sid].into())
    } else {
        strings
            .get(sid - CFF_STRINGS.len())
            .and_then(|range| table.get(range.clone()))
            .map(Into::into)
    }
}
