//! A character the chosen font lacks is looked for only in faces that have it.

use cosmic_text::{fontdb, Attrs, Buffer, Fallback, Family, FontSystem, Metrics, Shaping};
use unicode_script::Script;

/// No preset families, so every other face is the last resort.
struct NoPresets;

impl Fallback for NoPresets {
    fn common_fallback(&self) -> &[&'static str] {
        &[]
    }
    fn forbidden_fallback(&self) -> &[&'static str] {
        &[]
    }
    fn script_fallback(&self, _script: Script, _locale: &str) -> &[&'static str] {
        &[]
    }
}

const FIRA: &str = "fonts/FiraMono-Medium.ttf";
const ARABIC: &str = "fonts/NotoSansArabic.ttf";
const HEBREW: &str = "fonts/NotoSansHebrew.ttf";
const INTER: &str = "fonts/Inter-Regular.ttf";
/// Hangul syllables and kana whole, none of the letters and marks they are of.
const COMPOSED: &str = "fonts/ComposedCJK.otf";

/// A private use character none of the fonts here has.
const NOWHERE: char = '\u{10fffd}';

fn font_system(files: &[&str]) -> FontSystem {
    let mut db = fontdb::Database::new();
    for file in files {
        db.load_font_file(file).unwrap();
    }
    FontSystem::new_with_locale_and_db_and_fallback("en-US".into(), db, NoPresets)
}

/// Each glyph's byte index, face and id, in visual order.
fn shape(font_system: &mut FontSystem, text: &str) -> Vec<(usize, fontdb::ID, u16)> {
    let mut buffer = Buffer::new(font_system, Metrics::new(14.0, 20.0));
    let attrs = Attrs::new().family(Family::Name("Inter"));
    buffer.set_text(text, &attrs, Shaping::Advanced, None);
    buffer.shape_until_scroll(font_system, false);
    buffer
        .layout_runs()
        .flat_map(|run| run.glyphs.iter())
        .map(|g| (g.start, g.font_id, g.glyph_id))
        .collect()
}

/// The files shaping has opened: it keeps those it tries mapped.
fn tried(font_system: &FontSystem) -> usize {
    font_system
        .db()
        .faces()
        .filter(|face| matches!(face.source, fontdb::Source::SharedFile(..)))
        .count()
}

fn family(font_system: &FontSystem, id: fontdb::ID) -> String {
    font_system.db().face(id).unwrap().families[0].0.clone()
}

#[test]
fn a_character_no_face_has_tries_no_other_face() {
    let mut font_system = font_system(&[INTER, FIRA, ARABIC, HEBREW]);
    let glyphs = shape(&mut font_system, &format!("a{NOWHERE}b {NOWHERE}{NOWHERE}"));
    assert!(glyphs.iter().any(|g| g.2 == 0));
    assert_eq!(tried(&font_system), 1);
}

#[test]
fn only_faces_that_have_a_missing_character_are_tried() {
    let mut font_system = font_system(&[INTER, FIRA, ARABIC, HEBREW]);
    let glyphs = shape(&mut font_system, &format!("ab\u{5d0}\u{5d1}{NOWHERE}cd"));
    assert_eq!(tried(&font_system), 2);
    for (start, face, id) in glyphs {
        let hebrew = (2..6).contains(&start);
        assert_eq!(family(&font_system, face) == "Noto Sans Hebrew", hebrew);
        assert_eq!(id == 0, (6..10).contains(&start));
    }
}

#[test]
fn a_cluster_no_face_has_all_of_tries_no_other_face() {
    let mut font_system = font_system(&[INTER, FIRA, ARABIC, HEBREW]);
    // Hebrew letters with an Arabic vowel sign.
    let glyphs = shape(&mut font_system, "\u{5d0}\u{64e} \u{5d1}\u{64e}");
    assert!(glyphs.iter().any(|g| g.2 == 0));
    assert_eq!(tried(&font_system), 1);
}

#[test]
fn text_in_separate_letters_is_drawn_from_whole_characters() {
    let mut font_system = font_system(&[INTER, COMPOSED]);
    // 한국어 and が, in letters and marks as macOS writes file names.
    let text = "\u{1112}\u{1161}\u{11ab}\u{1100}\u{116e}\u{11a8}\u{110b}\u{1165} \u{304b}\u{3099}";
    let glyphs = shape(&mut font_system, text);
    assert_eq!(glyphs.len(), 5);
    for (start, face, id) in glyphs {
        assert_ne!(id, 0, "at {start}");
        if text[start..].chars().next() != Some(' ') {
            assert_eq!(family(&font_system, face), "Composed CJK Test");
        }
    }
}

#[test]
fn separate_letters_no_face_has_try_no_other_face() {
    let mut font_system = font_system(&[INTER, COMPOSED, HEBREW]);
    // 뷁 in letters, and き with a voicing mark: neither is in any font here.
    let glyphs = shape(
        &mut font_system,
        "\u{1107}\u{1170}\u{11b0} \u{304d}\u{3099}",
    );
    assert!(glyphs.iter().any(|g| g.2 == 0));
    assert_eq!(tried(&font_system), 1);
}

#[test]
fn glyphs_taken_over_keep_their_order() {
    let mut font_system = font_system(&[INTER, ARABIC, HEBREW]);
    let text = "a\u{5d0}b\u{5d1}c\u{5d2}".repeat(20);
    let starts: Vec<usize> = shape(&mut font_system, &text).iter().map(|g| g.0).collect();
    let mut sorted = starts.clone();
    sorted.sort_unstable();
    sorted.dedup();
    assert_eq!(sorted.len(), 120);
    assert_eq!(starts.len(), 120);

    // Right to left, the marks of a cluster staying with it.
    let text = "\u{628}\u{64e}\u{627}\u{628}".repeat(20);
    let glyphs = shape(&mut font_system, &text);
    assert!(glyphs.iter().all(|g| g.2 != 0));
    assert!(glyphs
        .iter()
        .all(|g| family(&font_system, g.1) == "Noto Sans Arabic"));
}

#[test]
fn a_font_added_later_is_found() {
    let mut font_system = font_system(&[INTER]);
    let has = |glyphs: Vec<(usize, fontdb::ID, u16)>| glyphs.iter().all(|g| g.2 != 0);
    assert!(!has(shape(&mut font_system, "\u{5d0}")));
    font_system.db_mut().load_font_file(HEBREW).unwrap();
    assert!(has(shape(&mut font_system, "\u{5d0}")));
}

#[test]
fn characters_read_in_the_background_are_found() {
    let mut font_system = font_system(&[INTER, HEBREW]);
    font_system.prepare_fallback();
    font_system.wait_for_fallback();
    let glyphs = shape(&mut font_system, "\u{5d0}");
    assert!(glyphs.iter().all(|g| g.2 != 0));
}
