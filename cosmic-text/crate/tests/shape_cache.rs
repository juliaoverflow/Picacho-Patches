//! The cache of shaped words: what tells words apart, and what it keeps.
#![cfg(feature = "shape-run-cache")]

use cosmic_text::{fontdb, Attrs, Buffer, Family, FontSystem, Metrics, Shaping};

fn font_system() -> FontSystem {
    let mut db = fontdb::Database::new();
    for file in ["fonts/Inter-Regular.ttf", "fonts/NotoSansHebrew.ttf"] {
        db.load_font_file(file).unwrap();
    }
    FontSystem::new_with_locale_and_db("en-US".into(), db)
}

fn glyphs(font_system: &mut FontSystem, text: &str) -> Vec<u16> {
    let mut buffer = Buffer::new(font_system, Metrics::new(14.0, 20.0));
    buffer.set_size(None, None);
    let attrs = Attrs::new().family(Family::Name("Inter"));
    buffer.set_text(text, &attrs, Shaping::Advanced, None);
    buffer.shape_until_scroll(font_system, false);
    buffer
        .layout_runs()
        .flat_map(|run| run.glyphs.iter().map(|g| g.glyph_id))
        .collect()
}

#[test]
fn a_bracket_shaped_right_to_left_isnt_reused_left_to_right() {
    let expected = glyphs(&mut font_system(), "a ( b");
    let mut font_system = font_system();
    glyphs(&mut font_system, "\u{5d0} ( \u{5d1}");
    assert_eq!(glyphs(&mut font_system, "a ( b"), expected);
}

#[test]
fn words_not_met_again_are_forgotten() {
    let mut font_system = font_system();
    let mut most = 0;
    for line in 0..400 {
        let text: String = (0..20).map(|word| format!("w{line}x{word} ")).collect();
        glyphs(&mut font_system, &text);
        font_system.shape_run_cache.line_shaped(text.len());
        most = most.max(font_system.shape_run_cache.len());
    }
    // 8,000 words in some 60 KB of text, of which two trims' worth is kept.
    assert!(most < 5000, "{most}");

    let long: String = (0..4000).map(|word| format!("l{word} ")).collect();
    assert!(long.len() > 16 * 1024);
    glyphs(&mut font_system, &long);
    font_system.shape_run_cache.line_shaped(long.len());
    assert!(font_system.shape_run_cache.is_empty());
}

#[test]
fn a_change_of_fonts_empties_the_cache() {
    let mut font_system = font_system();
    glyphs(&mut font_system, "word");
    assert!(!font_system.shape_run_cache.is_empty());
    font_system.db_mut();
    assert!(font_system.shape_run_cache.is_empty());
}
