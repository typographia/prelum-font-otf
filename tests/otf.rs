//! OpenType fonts: the container, the metrics, the names and the two pens.
//!
//! The real-font tests use Latin Modern (CFF) and DejaVu Sans (TrueType) from
//! the reference tree and compare with the values fontTools reports for the
//! same glyphs; the synthetic tests build the smallest font that exercises one
//! rule at a time.

use prelum_font_otf::{Error, Font, Segment};

// ----------------------------------------------------------------
// The real fonts
// ----------------------------------------------------------------

fn real(relative: &str) -> Option<Vec<u8>> {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../../refs")
        .join(relative);
    std::fs::read(path).ok()
}

fn latin_modern() -> Option<Vec<u8>> {
    real("engines/tectonic/tests/assets/lmroman12-regular.otf")
}

fn dejavu() -> Option<Vec<u8>> {
    real("engines/texlive-source/libs/gd/libgd-src/tests/freetype/DejaVuSans.ttf")
}

// ----------------------------------------------------------------
// A synthetic font, so one rule can be tested at a time
// ----------------------------------------------------------------

fn u16be(value: u16) -> [u8; 2] {
    value.to_be_bytes()
}

fn head(units_per_em: u16, loca_format: i16) -> Vec<u8> {
    let mut head = vec![0u8; 54];
    head[0..4].copy_from_slice(&0x0001_0000u32.to_be_bytes());
    head[12..16].copy_from_slice(&0x5F0F_3CF5u32.to_be_bytes());
    head[18..20].copy_from_slice(&u16be(units_per_em));
    head[50..52].copy_from_slice(&loca_format.to_be_bytes());
    head
}

fn maxp(glyphs: u16) -> Vec<u8> {
    let mut maxp = vec![0u8; 32];
    maxp[0..4].copy_from_slice(&0x0001_0000u32.to_be_bytes());
    maxp[4..6].copy_from_slice(&u16be(glyphs));
    maxp
}

fn hhea(long_metrics: u16) -> Vec<u8> {
    let mut hhea = vec![0u8; 36];
    hhea[0..4].copy_from_slice(&0x0001_0000u32.to_be_bytes());
    hhea[34..36].copy_from_slice(&u16be(long_metrics));
    hhea
}

fn hmtx(advances: &[u16], bearings: &[i16]) -> Vec<u8> {
    let mut hmtx = Vec::new();
    for (index, advance) in advances.iter().enumerate() {
        hmtx.extend(advance.to_be_bytes());
        hmtx.extend(bearings.get(index).copied().unwrap_or(0).to_be_bytes());
    }
    for bearing in bearings.iter().skip(advances.len()) {
        hmtx.extend(bearing.to_be_bytes());
    }
    hmtx
}

/// A `post` 2.0 table: standard indices, and Pascal strings for the rest.
fn post(names: &[Option<&[u8]>]) -> Vec<u8> {
    let mut post = vec![0u8; 34];
    post[0..4].copy_from_slice(&0x0002_0000u32.to_be_bytes());
    post[32..34].copy_from_slice(&u16be(names.len() as u16));
    let mut custom: Vec<&[u8]> = Vec::new();
    let mut indices = Vec::new();
    for name in names {
        match name {
            None => indices.push(0u16),
            Some(name) => {
                let index = standard_index(name).unwrap_or_else(|| {
                    let index = custom
                        .iter()
                        .position(|seen| seen == name)
                        .unwrap_or_else(|| {
                            custom.push(name);
                            custom.len() - 1
                        });
                    258 + index as u16
                });
                indices.push(index);
            }
        }
    }
    for index in &indices {
        post.extend(index.to_be_bytes());
    }
    for name in custom {
        post.push(name.len() as u8);
        post.extend_from_slice(name);
    }
    post
}

/// The standard Macintosh name a name is, if it is one.
fn standard_index(name: &[u8]) -> Option<u16> {
    const MAC: [&[u8]; 20] = [
        b".notdef",
        b".null",
        b"nonmarkingreturn",
        b"space",
        b"exclam",
        b"quotedbl",
        b"numbersign",
        b"dollar",
        b"percent",
        b"ampersand",
        b"quotesingle",
        b"parenleft",
        b"parenright",
        b"asterisk",
        b"plus",
        b"comma",
        b"hyphen",
        b"period",
        b"slash",
        b"zero",
    ];
    MAC.iter().position(|mac| *mac == name).map(|at| at as u16)
}

/// An sfnt around the tables, with checksums left at zero: the reader does
/// not check them.
fn sfnt(version: [u8; 4], mut tables: Vec<([u8; 4], Vec<u8>)>) -> Vec<u8> {
    tables.sort_by_key(|table| table.0);
    let count = tables.len();
    let mut out = Vec::new();
    out.extend_from_slice(&version);
    out.extend(u16be(count as u16));
    out.extend(u16be(0));
    out.extend(u16be(0));
    out.extend(u16be(0));
    let mut offset = 12 + 16 * count;
    let mut body = Vec::new();
    let mut entries = Vec::new();
    for (tag, data) in &tables {
        entries.push((*tag, offset, data.len()));
        body.extend_from_slice(data);
        let pad = (4 - data.len() % 4) % 4;
        body.resize(body.len() + pad, 0);
        offset += data.len() + pad;
    }
    for (tag, at, len) in entries {
        out.extend_from_slice(&tag);
        out.extend_from_slice(&0u32.to_be_bytes());
        out.extend_from_slice(&(at as u32).to_be_bytes());
        out.extend_from_slice(&(len as u32).to_be_bytes());
    }
    out.extend_from_slice(&body);
    out
}

/// A one-contour glyph: the points, their on-curve flags and the deltas.
fn simple_glyph(points: &[(i32, i32, bool)]) -> Vec<u8> {
    let mut glyph = Vec::new();
    glyph.extend(1i16.to_be_bytes());
    glyph.extend([0i16; 4].iter().flat_map(|value| value.to_be_bytes()));
    glyph.extend(u16be((points.len() - 1) as u16));
    glyph.extend(u16be(0));
    for (_, _, on) in points {
        glyph.push(if *on { 1 } else { 0 });
    }
    let mut x = 0i32;
    for (point, _, _) in points {
        glyph.extend(((point - x) as i16).to_be_bytes());
        x = *point;
    }
    let mut y = 0i32;
    for (_, point, _) in points {
        glyph.extend(((point - y) as i16).to_be_bytes());
        y = *point;
    }
    if glyph.len() % 2 == 1 {
        glyph.push(0);
    }
    glyph
}

/// A font of TrueType glyphs: `loca` is short, and every glyph is padded.
fn true_type(glyphs: &[Vec<u8>], units_per_em: u16, advances: &[u16]) -> Vec<u8> {
    let mut glyf = Vec::new();
    let mut loca = Vec::new();
    for glyph in glyphs {
        loca.push((glyf.len() / 2) as u16);
        glyf.extend_from_slice(glyph);
        if glyf.len() % 2 == 1 {
            glyf.push(0);
        }
    }
    loca.push((glyf.len() / 2) as u16);
    let mut loca_bytes = Vec::new();
    for offset in loca {
        loca_bytes.extend(offset.to_be_bytes());
    }
    sfnt(
        [0, 1, 0, 0],
        vec![
            (*b"head", head(units_per_em, 0)),
            (*b"maxp", maxp(glyphs.len() as u16)),
            (*b"hhea", hhea(advances.len() as u16)),
            (*b"hmtx", hmtx(advances, &[])),
            (*b"loca", loca_bytes),
            (*b"glyf", glyf),
        ],
    )
}

// ----------------------------------------------------------------
// CFF, built a table at a time
// ----------------------------------------------------------------

fn index(items: &[&[u8]]) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend(u16be(items.len() as u16));
    if items.is_empty() {
        return out;
    }
    out.push(4);
    let mut offset = 1u32;
    out.extend(offset.to_be_bytes());
    for item in items {
        offset += item.len() as u32;
        out.extend(offset.to_be_bytes());
    }
    for item in items {
        out.extend_from_slice(item);
    }
    out
}

/// A DICT operand, always five bytes so that a rebuilt DICT keeps its size.
fn dict_int(out: &mut Vec<u8>, value: i32) {
    out.push(29);
    out.extend(value.to_be_bytes());
}

/// A Top DICT: the charset, the charstrings and the Private DICT.
fn top_dict(charset: i32, charstrings: i32, private_size: i32, private_at: i32) -> Vec<u8> {
    let mut top = Vec::new();
    dict_int(&mut top, charset);
    top.push(15);
    dict_int(&mut top, charstrings);
    top.push(17);
    dict_int(&mut top, private_size);
    dict_int(&mut top, private_at);
    top.push(18);
    top
}

/// A CFF font of the given charstrings, charset string ids and local subrs.
fn cff(charstrings: &[&[u8]], names: &[u16], subrs: &[&[u8]]) -> Vec<u8> {
    let name_index = index(&[b"Test"]);
    let strings = index(&[]);
    let global = index(&[]);
    let mut charset = vec![0u8];
    for sid in names.iter().skip(1) {
        charset.extend(sid.to_be_bytes());
    }
    let charstrings_index = index(charstrings);
    let local = index(subrs);

    let mut private = Vec::new();
    dict_int(&mut private, 0);
    private.push(19);
    dict_int(&mut private, 0);
    private.push(20);
    dict_int(&mut private, 0);
    private.push(21);
    // The local subroutines follow the Private DICT, so their offset is its
    // length; the operand is the first five bytes.
    let private_len = private.len() as i32;
    private[1..5].copy_from_slice(&private_len.to_be_bytes());

    // The Top DICT's operands are five bytes each whatever their value, so a
    // placeholder DICT has the size the real one will have.
    let placeholder = top_dict(0, 0, private_len, 0);
    let top_len = index(&[&placeholder]).len();
    let base = 4 + name_index.len() + top_len + strings.len() + global.len();
    let charset_at = base;
    let charstrings_at = charset_at + charset.len();
    let private_at = charstrings_at + charstrings_index.len();

    let top = top_dict(
        charset_at as i32,
        charstrings_at as i32,
        private_len,
        private_at as i32,
    );
    let top_index = index(&[&top]);

    let mut out = vec![1, 0, 4, 4];
    out.extend(name_index);
    out.extend(top_index);
    out.extend(strings);
    out.extend(global);
    out.extend(charset);
    out.extend(charstrings_index);
    out.extend(private);
    out.extend(local);
    out
}

fn cff_font(charstrings: &[&[u8]], names: &[u16], subrs: &[&[u8]], advances: &[u16]) -> Vec<u8> {
    sfnt(
        *b"OTTO",
        vec![
            (*b"head", head(1000, 0)),
            (*b"maxp", maxp(charstrings.len() as u16)),
            (*b"hhea", hhea(advances.len() as u16)),
            (*b"hmtx", hmtx(advances, &[])),
            (*b"post", vec![0, 0, 3, 0]),
            (*b"CFF ", cff(charstrings, names, subrs)),
        ],
    )
}

/// A Type 2 number.
fn number(out: &mut Vec<u8>, value: i32) {
    if (-107..=107).contains(&value) {
        out.push((value + 139) as u8);
    } else if (108..=1131).contains(&value) {
        let value = value - 108;
        out.push((247 + value / 256) as u8);
        out.push((value % 256) as u8);
    } else if (-1131..=-108).contains(&value) {
        let value = -value - 108;
        out.push((251 + value / 256) as u8);
        out.push((value % 256) as u8);
    } else {
        out.push(28);
        out.extend((value as i16).to_be_bytes());
    }
}

// ----------------------------------------------------------------
// The container
// ----------------------------------------------------------------

#[test]
fn rule_success_the_directory_locates_each_table() {
    let data = true_type(
        &[simple_glyph(&[(0, 0, true), (100, 0, true)])],
        1000,
        &[500],
    );
    let font = Font::parse(&data).expect("a synthetic font reads");
    assert_eq!(font.units_per_em(), 1000);
    assert_eq!(font.len(), 1);

    assert!(matches!(Font::parse(b"not a font"), Err(Error::NotAFont)));
    assert!(matches!(
        Font::parse(b"wOFF0000000000000000"),
        Err(Error::Unsupported("WOFF"))
    ));

    // A directory entry that points past the end of the file.
    let mut broken = data.clone();
    let first = 12 + 8;
    broken[first..first + 4].copy_from_slice(&u32::MAX.to_be_bytes());
    assert!(Font::parse(&broken).is_err());
}

#[test]
fn a_font_without_head_is_refused() {
    let data = sfnt([0, 1, 0, 0], vec![(*b"maxp", maxp(1))]);
    assert!(matches!(
        Font::parse(&data),
        Err(Error::Malformed("no head table"))
    ));
}

// ----------------------------------------------------------------
// Metrics
// ----------------------------------------------------------------

#[test]
fn rule_success_a_metric_comes_from_the_last_long_metric() {
    // Two long metrics, four glyphs: the last two repeat the second advance.
    let mut hmtx = Vec::new();
    for advance in [500u16, 600] {
        hmtx.extend(advance.to_be_bytes());
        hmtx.extend(0i16.to_be_bytes());
    }
    hmtx.extend(10i16.to_be_bytes());
    hmtx.extend(20i16.to_be_bytes());
    let glyph = simple_glyph(&[(0, 0, true), (100, 0, true)]);
    let data = sfnt(
        [0, 1, 0, 0],
        vec![
            (*b"head", head(1000, 0)),
            (*b"maxp", maxp(4)),
            (*b"hhea", hhea(2)),
            (*b"hmtx", hmtx),
            (*b"loca", vec![0, 0, 0, 0, 0, 0, 0, 0, 0, 0]),
            (*b"glyf", glyph),
        ],
    );
    let font = Font::parse(&data).expect("a synthetic font reads");
    assert_eq!(font.advance(0), Some(500));
    assert_eq!(font.advance(1), Some(600));
    assert_eq!(font.advance(2), Some(600));
    assert_eq!(font.advance(3), Some(600));
    assert_eq!(font.advance(4), None);
}

// ----------------------------------------------------------------
// Names
// ----------------------------------------------------------------

#[test]
fn rule_success_a_glyph_is_named_by_the_program() {
    let notdef = vec![14];
    let mut a = Vec::new();
    number(&mut a, 10);
    number(&mut a, 20);
    a.push(21);
    a.push(14);
    let data = cff_font(&[&notdef, &a], &[0, 34], &[], &[500, 600]);
    let font = Font::parse(&data).expect("a synthetic CFF font reads");
    assert_eq!(font.glyph_id(b"A"), Some(1));
    assert_eq!(font.glyph_name(1), Some(b"A".as_slice()));
    assert_eq!(font.glyph_id(b"B"), None);
}

#[test]
fn a_true_type_font_names_its_glyphs_in_post() {
    let data = sfnt(
        [0, 1, 0, 0],
        vec![
            (*b"head", head(1000, 0)),
            (*b"maxp", maxp(2)),
            (*b"hhea", hhea(2)),
            (*b"hmtx", hmtx(&[500, 600], &[0, 0])),
            (*b"post", post(&[Some(b".notdef"), Some(b"A")])),
            (*b"loca", vec![0, 0, 0, 0, 0, 0]),
            (*b"glyf", vec![0, 0]),
        ],
    );
    let font = Font::parse(&data).expect("a synthetic font reads");
    assert_eq!(font.glyph_id(b"A"), Some(1));
    assert_eq!(font.glyph_name(1), Some(b"A".as_slice()));
}

#[test]
fn latin_modern_names_a_glyph_through_its_charset() {
    let Some(data) = latin_modern() else { return };
    let font = Font::parse(&data).expect("Latin Modern reads");
    assert_eq!(font.units_per_em(), 1000);
    assert_eq!(
        font.glyph_id(b"A"),
        Some(font.glyph_id_for_char('A').unwrap())
    );
    assert_eq!(
        font.glyph_name(font.glyph_id(b"A").unwrap()),
        Some(b"A".as_slice())
    );
    assert_eq!(font.advance(font.glyph_id(b"A").unwrap()), Some(734));
}

// ----------------------------------------------------------------
// The cmap
// ----------------------------------------------------------------

#[test]
fn rule_success_a_character_finds_its_glyph_in_the_cmap() {
    let Some(data) = dejavu() else { return };
    let font = Font::parse(&data).expect("DejaVu Sans reads");
    let a = font.glyph_id(b"A").expect("the font names A");
    assert_eq!(font.glyph_id_for_char('A'), Some(a));
    assert_eq!(font.advance(a), Some(1401));
    assert_eq!(font.glyph_id_for_char('\u{10FFFF}'), None);
}

#[test]
fn a_character_outside_the_bmp_is_found_in_a_format_12_table() {
    // A format 12 subtable with one group: U+1F600 is glyph 1.
    let mut cmap = Vec::new();
    cmap.extend(u16be(0));
    cmap.extend(u16be(1));
    cmap.extend(u16be(3));
    cmap.extend(u16be(10));
    cmap.extend(12u32.to_be_bytes());
    cmap.extend(u16be(12));
    cmap.extend(u16be(0));
    cmap.extend(16u32.to_be_bytes());
    cmap.extend(0u32.to_be_bytes());
    cmap.extend(1u32.to_be_bytes());
    cmap.extend(0x1F600u32.to_be_bytes());
    cmap.extend(0x1F600u32.to_be_bytes());
    cmap.extend(1u32.to_be_bytes());
    let data = sfnt(
        [0, 1, 0, 0],
        vec![
            (*b"head", head(1000, 0)),
            (*b"maxp", maxp(2)),
            (*b"hhea", hhea(2)),
            (*b"hmtx", hmtx(&[500, 600], &[0, 0])),
            (*b"cmap", cmap),
            (*b"loca", vec![0, 0, 0, 0, 0, 0]),
            (*b"glyf", vec![0, 0]),
        ],
    );
    let font = Font::parse(&data).expect("a synthetic font reads");
    assert_eq!(font.glyph_id_for_char('\u{1F600}'), Some(1));
    assert_eq!(font.glyph_id_for_char('A'), None);
}

// ----------------------------------------------------------------
// The TrueType pen
// ----------------------------------------------------------------

#[test]
fn rule_success_a_quadratic_curve_becomes_two_cubics() {
    let data = true_type(
        &[simple_glyph(&[
            (0, 0, true),
            (100, 100, false),
            (200, 0, true),
        ])],
        1000,
        &[500],
    );
    let font = Font::parse(&data).expect("a synthetic font reads");
    let outline = font.outline_units(0).unwrap().expect("a glyph");
    assert_eq!(
        outline.segments,
        vec![
            Segment::MoveTo(0, 0),
            // 0 + 2/3 * 100 = 66.67, and 200 + 2/3 * (100 - 200) = 133.33.
            Segment::CurveTo(67, 67, 133, 67, 200, 0),
            Segment::Close,
        ]
    );
}

#[test]
fn two_off_curve_points_meet_halfway() {
    // A contour of four off-curve points is a diamond of four curves.
    let data = true_type(
        &[simple_glyph(&[
            (100, 0, false),
            (200, 100, false),
            (100, 200, false),
            (0, 100, false),
        ])],
        1000,
        &[500],
    );
    let font = Font::parse(&data).expect("a synthetic font reads");
    let outline = font.outline_units(0).unwrap().expect("a glyph");
    // The start is the midpoint of the last and the first: (50, 50).
    assert_eq!(outline.segments[0], Segment::MoveTo(50, 50));
    assert!(outline
        .segments
        .iter()
        .any(|segment| matches!(segment, Segment::CurveTo(..))));
    assert_eq!(outline.segments.last(), Some(&Segment::Close));
}

#[test]
fn rule_success_a_composite_glyph_places_its_components() {
    let line = simple_glyph(&[(0, 0, true), (100, 0, true)]);
    let mut composite = Vec::new();
    composite.extend((-1i16).to_be_bytes());
    composite.extend([0i16; 4].iter().flat_map(|value| value.to_be_bytes()));
    composite.extend(0x0003u16.to_be_bytes()); // words, xy values
    composite.extend(0u16.to_be_bytes());
    composite.extend(10i16.to_be_bytes());
    composite.extend(20i16.to_be_bytes());
    let data = true_type(&[line, composite], 1000, &[500, 600]);
    let font = Font::parse(&data).expect("a synthetic font reads");
    let outline = font.outline_units(1).unwrap().expect("a glyph");
    assert_eq!(
        outline.segments,
        vec![
            Segment::MoveTo(10, 20),
            Segment::LineTo(110, 20),
            Segment::Close,
        ]
    );
}

// ----------------------------------------------------------------
// The Type 2 pen
// ----------------------------------------------------------------

#[test]
fn rule_success_a_charstring_runs_on_the_operand_stack() {
    let notdef = vec![14];
    let mut a = Vec::new();
    number(&mut a, 10);
    number(&mut a, 20);
    a.push(21);
    number(&mut a, 30);
    number(&mut a, 0);
    a.push(5);
    number(&mut a, 0);
    number(&mut a, 40);
    a.push(5);
    a.push(14);
    let data = cff_font(&[&notdef, &a], &[0, 34], &[], &[500, 600]);
    let font = Font::parse(&data).expect("a synthetic CFF font reads");
    let outline = font.outline_units(1).unwrap().expect("a glyph");
    assert_eq!(
        outline.segments,
        vec![
            Segment::MoveTo(10, 20),
            Segment::LineTo(40, 20),
            Segment::LineTo(40, 60),
            Segment::Close,
        ]
    );
    assert_eq!(outline.width, 600);
}

#[test]
fn rule_success_a_subroutine_index_is_biased() {
    // One local subroutine, so the bias is 107 and subroutine 0 is -107.
    let mut subr = Vec::new();
    number(&mut subr, 30);
    number(&mut subr, 0);
    subr.push(5);
    subr.push(11);

    let notdef = vec![14];
    let mut a = Vec::new();
    number(&mut a, 10);
    number(&mut a, 20);
    a.push(21);
    number(&mut a, -107);
    a.push(10);
    a.push(14);
    let data = cff_font(&[&notdef, &a], &[0, 34], &[&subr], &[500, 600]);
    let font = Font::parse(&data).expect("a synthetic CFF font reads");
    let outline = font.outline_units(1).unwrap().expect("a glyph");
    assert_eq!(
        outline.segments,
        vec![
            Segment::MoveTo(10, 20),
            Segment::LineTo(40, 20),
            Segment::Close,
        ]
    );
}

#[test]
fn rule_success_a_hint_mask_consumes_its_stems() {
    // One vertical stem, then a mask byte of 0xFF.  If the byte were read as
    // a number the pen would move by 116 units before the line.
    let notdef = vec![14];
    let mut a = Vec::new();
    number(&mut a, 0);
    number(&mut a, 100);
    a.push(3); // vstem
    a.push(19); // hintmask
    a.push(0xFF);
    number(&mut a, 10);
    number(&mut a, 20);
    a.push(21);
    number(&mut a, 30);
    number(&mut a, 0);
    a.push(5);
    a.push(14);
    let data = cff_font(&[&notdef, &a], &[0, 34], &[], &[500, 600]);
    let font = Font::parse(&data).expect("a synthetic CFF font reads");
    let outline = font.outline_units(1).unwrap().expect("a glyph");
    assert_eq!(
        outline.segments,
        vec![
            Segment::MoveTo(10, 20),
            Segment::LineTo(40, 20),
            Segment::Close,
        ]
    );
}

#[test]
fn latin_modern_draws_a_cff_glyph() {
    let Some(data) = latin_modern() else { return };
    let font = Font::parse(&data).expect("Latin Modern reads");
    let a = font.glyph_id(b"A").expect("the font names A");
    let outline = font.outline_units(a).unwrap().expect("a glyph");
    assert_eq!(outline.segments[0], Segment::MoveTo(702, 0));
    assert!(outline.segments.len() > 10);
    assert_eq!(outline.width, 734);
}

#[test]
fn dejavu_draws_a_true_type_glyph() {
    let Some(data) = dejavu() else { return };
    let font = Font::parse(&data).expect("DejaVu Sans reads");
    let a = font.glyph_id(b"A").expect("the font names A");
    let outline = font.outline_units(a).unwrap().expect("a glyph");
    assert_eq!(outline.segments[0], Segment::MoveTo(700, 1294));
    assert_eq!(outline.width, 1401);
}

// ----------------------------------------------------------------
// Scaling
// ----------------------------------------------------------------

#[test]
fn rule_success_the_outline_is_scaled_by_units_per_em() {
    let data = true_type(
        &[simple_glyph(&[(100, 0, true), (200, 0, true)])],
        1000,
        &[500],
    );
    let font = Font::parse(&data).expect("a synthetic font reads");
    // 10 pt is 655360 scaled points, and 100 units of 1000 is a tenth of an em.
    let outline = font.outline(0, 655_360).unwrap().expect("a glyph");
    assert_eq!(outline.segments[0], Segment::MoveTo(65_536, 0));
    assert_eq!(outline.segments[1], Segment::LineTo(131_072, 0));
}
