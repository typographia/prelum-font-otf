//! The sfnt container, and the tables that describe the font as a whole.
//!
//! An sfnt is a version, a count, a directory sorted by tag, and the tables.
//! A table's offset is from the start of the file and its length is in bytes;
//! every table starts on a four-byte boundary.  The reader looks a table up by
//! tag and hands back the slice, so a table that is missing and a table that
//! is short are the only two failures it can meet.

use crate::names::MAC_NAMES;
use crate::Error;

/// One table, as the directory places it.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Table {
    /// The four-byte tag.
    pub tag: [u8; 4],
    /// Where the table starts.
    pub offset: usize,
    /// How long it is.
    pub len: usize,
}

/// The table directory.
#[derive(Clone, Debug)]
pub(crate) struct Directory {
    tables: Vec<Table>,
}

impl Directory {
    /// Read the header and the directory.
    ///
    /// # Errors
    ///
    /// Fails when the version is not one of the four that name an sfnt, or
    /// when a table points outside the file.
    pub(crate) fn parse(data: &[u8]) -> Result<Directory, Error> {
        let version = data.get(..4).ok_or(Error::Malformed("truncated font"))?;
        match version {
            [0, 1, 0, 0] | b"OTTO" | b"true" | b"typ1" => {}
            b"ttcf" => return Err(Error::Unsupported("font collection")),
            b"wOFF" => return Err(Error::Unsupported("WOFF")),
            b"wOF2" => return Err(Error::Unsupported("WOFF2")),
            _ => return Err(Error::NotAFont),
        }
        let count = usize::from(u16_at(data, 4)?);
        let mut tables = Vec::with_capacity(count);
        for index in 0..count {
            let at = 12 + 16 * index;
            let tag: [u8; 4] = data
                .get(at..at + 4)
                .ok_or(Error::Malformed("truncated directory"))?
                .try_into()
                .expect("four bytes");
            let offset = usize::try_from(u32_at(data, at + 8)?)
                .map_err(|_| Error::Malformed("table offset"))?;
            let len = usize::try_from(u32_at(data, at + 12)?)
                .map_err(|_| Error::Malformed("table length"))?;
            let inside = offset.checked_add(len).is_some_and(|end| end <= data.len());
            if !inside {
                return Err(Error::Malformed("table outside the file"));
            }
            tables.push(Table { tag, offset, len });
        }
        Ok(Directory { tables })
    }

    /// One table's bytes, if the directory has it.
    pub(crate) fn find<'a>(&self, data: &'a [u8], tag: &[u8; 4]) -> Option<&'a [u8]> {
        self.tables
            .iter()
            .find(|table| &table.tag == tag)
            .and_then(|table| data.get(table.offset..table.offset + table.len))
    }

    /// One table's bytes, which the reader cannot do without.
    ///
    /// # Errors
    ///
    /// Fails when the directory does not have the table.
    pub(crate) fn require<'a>(&self, data: &'a [u8], tag: &[u8; 4]) -> Result<&'a [u8], Error> {
        self.find(data, tag).ok_or(Error::Malformed(missing(tag)))
    }
}

/// What a missing table is called in a message.
fn missing(tag: &[u8; 4]) -> &'static str {
    match tag {
        b"head" => "no head table",
        b"maxp" => "no maxp table",
        b"hhea" => "no hhea table",
        b"hmtx" => "no hmtx table",
        b"loca" => "no loca table",
        b"glyf" => "no glyf table",
        b"cmap" => "no cmap table",
        _ => "missing table",
    }
}

/// A big-endian `u16` at a byte offset.
pub(crate) fn u16_at(data: &[u8], at: usize) -> Result<u16, Error> {
    let bytes = data
        .get(at..at + 2)
        .ok_or(Error::Malformed("truncated table"))?;
    Ok(u16::from_be_bytes(bytes.try_into().expect("two bytes")))
}

/// A big-endian `i16` at a byte offset.
pub(crate) fn i16_at(data: &[u8], at: usize) -> Result<i16, Error> {
    let bytes = data
        .get(at..at + 2)
        .ok_or(Error::Malformed("truncated table"))?;
    Ok(i16::from_be_bytes(bytes.try_into().expect("two bytes")))
}

/// A big-endian `u32` at a byte offset.
pub(crate) fn u32_at(data: &[u8], at: usize) -> Result<u32, Error> {
    let bytes = data
        .get(at..at + 4)
        .ok_or(Error::Malformed("truncated table"))?;
    Ok(u32::from_be_bytes(bytes.try_into().expect("four bytes")))
}

/// The glyph names `post` 2.0 gives, by glyph id.
///
/// The table lists an index per glyph; 0 to 257 are the standard Macintosh
/// names and 258 and up are the Pascal strings that follow, in the order the
/// indices first use them.  A font that names nothing (`post` 3.0) gives
/// `None` for every glyph, which is not an error: the CFF charset may still
/// name them.
pub(crate) fn post_names(post: &[u8], num_glyphs: u16) -> Result<Vec<Option<Box<[u8]>>>, Error> {
    let count = usize::from(num_glyphs);
    match u32_at(post, 0)? {
        0x0001_0000 => Ok((0..count)
            .map(|glyph| MAC_NAMES.get(glyph).map(|name| (*name).into()))
            .collect()),
        0x0002_0000 => {
            let given = usize::from(u16_at(post, 32)?);
            let mut indices = Vec::with_capacity(given);
            for glyph in 0..given {
                indices.push(u16_at(post, 34 + 2 * glyph)?);
            }
            let wanted = indices
                .iter()
                .filter(|index| **index >= 258)
                .map(|index| usize::from(*index) - 258 + 1)
                .max()
                .unwrap_or(0);
            let mut custom: Vec<Box<[u8]>> = Vec::with_capacity(wanted);
            let mut at = 34 + 2 * given;
            while custom.len() < wanted {
                let len = usize::from(*post.get(at).ok_or(Error::Malformed("post glyph names"))?);
                at += 1;
                let name = post
                    .get(at..at + len)
                    .ok_or(Error::Malformed("post glyph names"))?;
                custom.push(name.into());
                at += len;
            }
            Ok(indices
                .iter()
                .take(count)
                .map(|index| {
                    let index = usize::from(*index);
                    if index < MAC_NAMES.len() {
                        Some(MAC_NAMES[index].into())
                    } else {
                        custom.get(index - 258).cloned()
                    }
                })
                .chain(core::iter::repeat(None).take(count.saturating_sub(given)))
                .collect())
        }
        _ => Ok(vec![None; count]),
    }
}

/// The glyphs by name, sorted, with the first glyph of a repeated name.
pub(crate) fn name_index(names: Vec<Option<Box<[u8]>>>) -> Vec<(Box<[u8]>, u16)> {
    let mut index: Vec<(Box<[u8]>, u16)> = names
        .into_iter()
        .enumerate()
        .filter_map(|(glyph, name)| {
            name.map(|name| (name, u16::try_from(glyph).unwrap_or(u16::MAX)))
        })
        .collect();
    index.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.cmp(&b.1)));
    index.dedup_by(|a, b| a.0 == b.0);
    index
}
