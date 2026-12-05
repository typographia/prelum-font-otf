//! OpenType metrics through the engine's trait.
//!
//! The font is Latin Modern Mono from the reference tree, which is the font
//! dvisvgm's own tests use.  A checkout without refs skips, like the expand
//! tests do.

use std::path::Path;
use std::sync::Arc;

use prelum_font::{Metrics, DESIGN_SIZE};
use prelum_font_otf::{Font, OtfFont};

const FONT: &str = "lmmono12-regular.otf";

fn font_bytes() -> Option<Vec<u8>> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join(
        "../../../refs/engines/texlive-source/texk/dvisvgm/dvisvgm-src/tests/data/lmmono12-regular.otf",
    );
    std::fs::read(path).ok()
}

#[test]
fn a_glyph_has_the_advance_the_font_gives_it() {
    let Some(bytes) = font_bytes() else {
        eprintln!("skipping: refs/ is not checked out");
        return;
    };
    let font = OtfFont::parse(&bytes, DESIGN_SIZE).expect("a valid OpenType font");
    let glyph = font.glyph('A').expect("the cmap has A");
    let info = font.glyph_info(glyph).expect("A has metrics");
    // 515 units at 1000 per em, 10pt: 515 * 655360 / 1000 = 337510.4,
    // rounded to 337510.
    assert_eq!(font.units_per_em(), 1000);
    assert_eq!(font.advance(glyph), Some(337_510));
    assert_eq!(info.width, 337_510);
    // The outline is 625 units tall and has no ink below the baseline.
    assert_eq!(info.height, 409_600);
    assert_eq!(info.depth, 0);
    assert_eq!(font.glyph('A'), font.glyph('A'));
    assert_ne!(font.glyph('A'), font.glyph('B'));
}

#[test]
fn the_trait_answers_by_glyph_id() {
    let Some(bytes) = font_bytes() else {
        eprintln!("skipping: refs/ is not checked out");
        return;
    };
    let font = OtfFont::parse(&bytes, DESIGN_SIZE).expect("a valid OpenType font");
    let glyph = font.glyph('A').expect("the cmap has A");
    let metrics: &dyn Metrics = &font;
    assert!(metrics.char_exists(glyph));
    assert_eq!(metrics.char_info(glyph).map(|info| info.width), Some(337_510));
    assert_eq!(metrics.size(), DESIGN_SIZE);
    assert_eq!(metrics.design_size(), DESIGN_SIZE);
    assert_eq!(metrics.units_per_em(), 1000);
    assert_eq!(metrics.params().len(), 8, "the eight synthesised values");
    assert_eq!(metrics.extensible().len(), 0);
    assert!(metrics.lig_kern().is_empty());
}

#[test]
fn two_uses_of_the_same_font_are_one_program() {
    let Some(bytes) = font_bytes() else {
        eprintln!("skipping: refs/ is not checked out");
        return;
    };
    let program = Arc::new(Font::parse(&bytes).expect("a valid font"));
    let one = OtfFont::new(program.clone(), DESIGN_SIZE);
    let same = OtfFont::new(program, DESIGN_SIZE);
    let larger = OtfFont::parse(&bytes, 2 * DESIGN_SIZE).expect("a valid font");
    assert_eq!(one, same, "one program at one size");
    assert_ne!(one, larger, "a different size is a different use");
    assert_eq!(one, one.clone());
}
