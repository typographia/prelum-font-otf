//! OpenType fonts: the sfnt container, its metrics, and its outlines.
//!
//! A TFM says how wide a glyph is and nothing about its shape.  An OpenType
//! font is a container of tables: `head` says how many units make an em,
//! `hmtx` gives the advances, `cmap` says which glyph a character is, and the
//! shape is either a set of quadratic contours in `glyf` or a Type 2
//! charstring in `CFF `.  This crate reads all of them and turns either
//! program into the same [Outline], so the caller does not have to know which
//! one it has.
//!
//! Two lookups meet here.  `cmap` answers "which glyph is this character", and
//! `post` or the CFF charset answers "what is this glyph called".  TeX's codes
//! are slots in an encoding, so the name is the bridge: the driver maps a code
//! to a name through the `.enc` file and the name to a glyph through the
//! program.
//!
//! The metrics are the font's own: `hmtx` in font units.  A pdfTeX personality
//! still takes its layout from the TFM (`docs/07-spec.md` 5.2); the numbers
//! here are what an `xetex` personality will use, and what a driver needs when
//! it has no TFM at all.
//!
//! Not modelled: CFF2 (a variable font's outline table), CID-keyed CFF (whose
//! glyphs have CIDs, not names), and a composite glyph that matches component
//! points instead of giving an offset.  Each is reported as [Error::Unsupported]
//! rather than drawn wrong.

mod cff;
mod cmap;
mod glyf;
mod math;
mod metrics;
mod names;
mod sfnt;
mod type2;

pub use metrics::{scale_units, OtfFont};
pub use prelum_type1::{Outline, Path, Scaled, Segment};

use core::fmt;

/// Why a font could not be read or drawn.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Error {
    /// The file is not an sfnt: its version is none of the four that name one.
    NotAFont,
    /// A structure the format requires is missing or malformed.
    Malformed(&'static str),
    /// A structure the reader does not implement.
    Unsupported(&'static str),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::NotAFont => f.write_str("not an OpenType font"),
            Error::Malformed(what) => write!(f, "malformed OpenType font: {what}"),
            Error::Unsupported(what) => write!(f, "unsupported OpenType structure: {what}"),
        }
    }
}

impl std::error::Error for Error {}

/// An OpenType font.
#[derive(Clone, Debug)]
pub struct Font {
    /// The file, kept so that a table can be read on demand and so that a
    /// caller can hand the program to an embedder.
    data: Vec<u8>,
    /// Where the tables are.
    directory: sfnt::Directory,
    /// How many font units make an em.
    units_per_em: i32,
    /// How many glyphs the font has.
    num_glyphs: u16,
    /// How many advances `hmtx` spells out; the rest repeat the last one.
    number_of_h_metrics: u16,
    /// The glyphs, by name, sorted so that a lookup is a binary search.
    names: Vec<(Box<[u8]>, u16)>,
    /// Where the shapes are.
    outlines: Outlines,
    /// The MATH table, when the font has a usable one.
    math: Option<math::Math>,
}

/// The outline table the font has.
#[derive(Clone, Debug)]
enum Outlines {
    /// A CFF font: Type 2 charstrings.
    Cff(cff::Cff),
    /// A TrueType font: quadratic contours.
    Glyf(glyf::Glyf),
}

impl Font {
    /// Read an OpenType or TrueType font.
    ///
    /// # Errors
    ///
    /// Fails when the file is not an sfnt, when a table the reader needs is
    /// missing, or when a structure it does not implement is the only one
    /// present.
    pub fn parse(data: &[u8]) -> Result<Font, Error> {
        let directory = sfnt::Directory::parse(data)?;
        let head = directory.require(data, b"head")?;
        let units_per_em = i32::from(sfnt::u16_at(head, 18)?);
        if !(16..=16_384).contains(&units_per_em) {
            return Err(Error::Malformed("head.unitsPerEm"));
        }
        let index_to_loc_format = sfnt::i16_at(head, 50)?;
        if index_to_loc_format != 0 && index_to_loc_format != 1 {
            return Err(Error::Malformed("head.indexToLocFormat"));
        }

        let maxp = directory.require(data, b"maxp")?;
        let num_glyphs = sfnt::u16_at(maxp, 4)?;
        if num_glyphs == 0 {
            return Err(Error::Malformed("maxp.numGlyphs"));
        }

        let hhea = directory.require(data, b"hhea")?;
        let number_of_h_metrics = sfnt::u16_at(hhea, 34)?;
        if number_of_h_metrics == 0 || number_of_h_metrics > num_glyphs {
            return Err(Error::Malformed("hhea.numberOfHMetrics"));
        }

        let hmtx = directory.require(data, b"hmtx")?;
        let needed = 4 * usize::from(number_of_h_metrics)
            + 2 * usize::from(num_glyphs - number_of_h_metrics);
        if hmtx.len() < needed {
            return Err(Error::Malformed("hmtx"));
        }

        let cff = match directory.find(data, b"CFF ") {
            Some(table) => Some(cff::Cff::parse(table)?),
            None => {
                if directory.find(data, b"CFF2").is_some() {
                    return Err(Error::Unsupported("CFF2"));
                }
                None
            }
        };

        let outlines = match &cff {
            Some(cff) => Outlines::Cff(cff.clone()),
            None => {
                directory.require(data, b"glyf")?;
                let loca = directory.require(data, b"loca")?;
                Outlines::Glyf(glyf::Glyf::parse(loca, num_glyphs, index_to_loc_format)?)
            }
        };

        let mut names = match &cff {
            Some(cff) if cff.has_names() => cff.names().to_vec(),
            _ => match directory.find(data, b"post") {
                Some(post) => sfnt::post_names(post, num_glyphs)?,
                None => vec![None; usize::from(num_glyphs)],
            },
        };
        names.resize(usize::from(num_glyphs), None);
        let names = sfnt::name_index(names);

        // A MATH table is optional, and a malformed one does not make the
        // font unreadable: it makes it a font without math parameters, which
        // xetex treats the same way (isOpenTypeMathFont is false).
        let math = directory
            .find(data, b"MATH")
            .and_then(|table| math::Math::parse(table).ok());

        Ok(Font {
            data: data.to_vec(),
            directory,
            units_per_em,
            num_glyphs,
            number_of_h_metrics,
            names,
            outlines,
            math,
        })
    }

    /// The units per em: 1000 or 2048 for almost every font.
    #[must_use]
    pub fn units_per_em(&self) -> i32 {
        self.units_per_em
    }

    /// The number of glyphs in the font.
    #[must_use]
    pub fn len(&self) -> usize {
        usize::from(self.num_glyphs)
    }

    /// Whether the font has no glyphs, which no valid font does.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.num_glyphs == 0
    }

    /// The MATH table, when the font has one.
    #[must_use]
    pub(crate) fn math(&self) -> Option<&math::Math> {
        self.math.as_ref()
    }

    /// The font program, as it was read.
    #[must_use]
    pub fn program(&self) -> &[u8] {
        &self.data
    }

    /// The advance of a glyph, in font units.
    ///
    /// A glyph past `numberOfHMetrics` repeats the last advance, which is how
    /// a run of narrow glyphs costs two bytes each instead of four.
    #[must_use]
    pub fn advance(&self, glyph: u16) -> Option<i32> {
        if glyph >= self.num_glyphs {
            return None;
        }
        let hmtx = self.table(b"hmtx")?;
        let last = self.number_of_h_metrics - 1;
        let at = 4 * usize::from(glyph.min(last));
        sfnt::u16_at(hmtx, at).ok().map(i32::from)
    }

    /// The glyph a name refers to.
    ///
    /// The name is the one the encoding or the program gives, such as `A` or
    /// `fi`; a program that names no glyphs has none, which is not an error.
    #[must_use]
    pub fn glyph_id(&self, name: &[u8]) -> Option<u16> {
        self.names
            .binary_search_by(|(glyph, _)| glyph.as_ref().cmp(name))
            .ok()
            .map(|at| self.names[at].1)
    }

    /// The name of a glyph, if the program gives one.
    #[must_use]
    pub fn glyph_name(&self, glyph: u16) -> Option<&[u8]> {
        self.names
            .iter()
            .find(|(_, id)| *id == glyph)
            .map(|(name, _)| name.as_ref())
    }

    /// The glyph a character maps to through `cmap`.
    #[must_use]
    pub fn glyph_id_for_char(&self, character: char) -> Option<u16> {
        let cmap = self.table(b"cmap")?;
        cmap::lookup(cmap, u32::from(character)).filter(|glyph| *glyph < self.num_glyphs)
    }

    /// The outline of a glyph in font units.
    ///
    /// `Ok(None)` means the glyph is past the end of the font; an empty glyph
    /// (a space) is `Some` with no segments.
    ///
    /// # Errors
    ///
    /// Fails when the glyph's program uses an operator the reader does not
    /// implement.
    pub fn outline_units(&self, glyph: u16) -> Result<Option<Outline>, Error> {
        if glyph >= self.num_glyphs {
            return Ok(None);
        }
        let mut outline = match &self.outlines {
            Outlines::Cff(cff) => {
                let table = self
                    .table(b"CFF ")
                    .ok_or(Error::Malformed("CFF table disappeared"))?;
                cff.outline(table, glyph)?
            }
            Outlines::Glyf(glyf) => {
                let table = self
                    .table(b"glyf")
                    .ok_or(Error::Malformed("glyf table disappeared"))?;
                glyf.outline(table, glyph)?
            }
        };
        outline.width = self.advance(glyph).unwrap_or(0);
        Ok(Some(outline))
    }

    /// The outline of a glyph scaled to `size`.
    ///
    /// # Errors
    ///
    /// Fails when the glyph's program uses an operator the reader does not
    /// implement.
    pub fn outline(&self, glyph: u16, size: Scaled) -> Result<Option<Path>, Error> {
        Ok(self
            .outline_units(glyph)?
            .map(|outline| outline.at(size, self.units_per_em)))
    }

    /// One table, if the directory has it.
    fn table(&self, tag: &[u8; 4]) -> Option<&[u8]> {
        self.directory.find(&self.data, tag)
    }
}
