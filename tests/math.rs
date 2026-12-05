//! The MATH table: constants into font parameters, and the TeX-facing aliases.
//!
//! The reference numbers are xelatex's, read out of \fontdimen with \count so
//! they are scaled points, not a rounded "2.5pt" transcript.

use prelum_font::{Metrics, DESIGN_SIZE};
use prelum_font_otf::OtfFont;

const MATH_FONT: &str = "/usr/share/texmf/fonts/opentype/public/lm-math/latinmodern-math.otf";

fn font_bytes() -> Option<Vec<u8>> {
    std::fs::read(MATH_FONT).ok()
}

#[test]
fn debug_glyphs() {
    if std::env::var_os("DUMP").is_none() {
        return;
    }
    let Some(bytes) = font_bytes() else { return };
    let font = OtfFont::parse(&bytes, DESIGN_SIZE).expect("a valid OpenType font");
    for c in ['x', '2', 'a', 'b'] {
        let g = font.glyph(c).expect("cmap");
        let info = font.glyph_info(g).expect("metrics");
        eprintln!("{c}: gid={g} h={} d={} w={} italic={}", info.height, info.depth, info.width, info.italic);
    }
}

#[test]
fn the_constants_land_at_fontdimen_ten() {
    let Some(bytes) = font_bytes() else {
        eprintln!("skipping: Latin Modern Math is not installed");
        return;
    };
    let font = OtfFont::parse(&bytes, DESIGN_SIZE).expect("a valid OpenType font");
    let params: &dyn Metrics = &font;
    // 8 synthesised values, fontdimen 9, then 56 constants.
    assert_eq!(params.params().len(), 65);
    assert_eq!(params.param(8), Some(65), "fontdimen 9 is the count");
    assert_eq!(params.param(9), Some(70), "scriptPercentScaleDown");
    assert_eq!(params.param(10), Some(50), "scriptScriptPercentScaleDown");
    assert_eq!(params.param(14), Some(163_840), "axisHeight = 2.5pt");
    assert_eq!(params.param(19), Some(131_072), "subscriptBaselineDropMin");
    assert_eq!(params.param(20), Some(237_896), "superscriptShiftUp = 3.63pt");
    assert_eq!(
        params.param(21),
        Some(189_399),
        "superscriptShiftUpCramped = 2.89pt"
    );
    assert_eq!(params.param(64), Some(60), "radicalDegreeBottomRaisePercent");
}

#[test]
fn the_tex_facing_aliases_are_the_math_table_values() {
    let Some(bytes) = font_bytes() else {
        eprintln!("skipping: Latin Modern Math is not installed");
        return;
    };
    let font = OtfFont::parse(&bytes, DESIGN_SIZE).expect("a valid OpenType font");
    let metrics: &dyn Metrics = &font;
    // prelum-math asks for TFM parameter 21 when it means axis height.
    assert_eq!(metrics.mathsy_param(21), Some(163_840));
    // sup1 is superscriptShiftUp (MATH constant 11), not the TFM slot 12.
    assert_eq!(metrics.mathsy_param(12), Some(237_896));
    // sub_drop (fontdimen 19) is subscriptBaselineDropMin (constant 10).
    assert_eq!(metrics.mathsy_param(18), Some(131_072));
    // quad is the font size, whatever the table says.
    assert_eq!(metrics.mathsy_param(5), Some(DESIGN_SIZE));
    // mathex 7 is default rule thickness := fractionRuleThickness.
    assert_eq!(metrics.mathex_param(7), metrics.param(9 + 38));
    assert_eq!(metrics.mathex_param(12), metrics.param(9 + 26));
}

#[test]
fn a_font_without_math_keeps_the_eight_values() {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(
        "../../../refs/engines/texlive-source/texk/dvisvgm/dvisvgm-src/tests/data/lmmono12-regular.otf",
    );
    let Ok(bytes) = std::fs::read(path) else {
        eprintln!("skipping: refs/ is not checked out");
        return;
    };
    let font = OtfFont::parse(&bytes, DESIGN_SIZE).expect("a valid OpenType font");
    let metrics: &dyn Metrics = &font;
    assert_eq!(metrics.params().len(), 8);
    assert_eq!(metrics.mathsy_param(4), metrics.param(4));
}
