//! Which faces have which characters, so that a character the preset fonts
//! lack is looked for only in faces that have it.

use alloc::boxed::Box;
use alloc::sync::Arc;
use alloc::vec::Vec;
use skrifa::MetadataProvider as _;

use crate::{HashMap, HashSet};

/// Characters as sorted, disjoint, inclusive ranges.
type Ranges = Box<[(u32, u32)]>;

/// The characters of every face, read from their character maps.
#[derive(Default)]
pub(crate) struct Coverage {
    /// Faces with the same characters (the weights of a family) share an entry.
    sets: HashMap<Ranges, Vec<fontdb::ID>>,
    seen: HashSet<fontdb::ID>,
}

impl Coverage {
    /// Reads the faces of `db` that weren't read yet.
    pub(crate) fn add(&mut self, db: &fontdb::Database) {
        for face in db.faces() {
            if !self.seen.insert(face.id) {
                continue;
            }
            let ranges = db.with_face_data(face.id, |data, index| {
                let font = skrifa::FontRef::from_index(data, index).ok()?;
                let mut chars: Vec<u32> = font.charmap().mappings().map(|(c, _)| c).collect();
                chars.sort_unstable();
                let mut ranges: Vec<(u32, u32)> = Vec::new();
                for c in chars {
                    match ranges.last_mut() {
                        Some(last) if c <= last.1 + 1 => last.1 = c,
                        _ => ranges.push((c, c)),
                    }
                }
                Some(ranges.into_boxed_slice())
            });
            if let Some(Some(ranges)) = ranges {
                self.sets.entry(ranges).or_default().push(face.id);
            }
        }
    }

    pub(crate) fn faces_with(&self, c: char) -> Arc<[fontdb::ID]> {
        let c = u32::from(c);
        self.sets
            .iter()
            .filter(|(ranges, _)| {
                let after = ranges.partition_point(|&(start, _)| start <= c);
                after > 0 && ranges[after - 1].1 >= c
            })
            .flat_map(|(_, faces)| faces.iter().copied())
            .collect()
    }
}

/// [`Coverage`] as far as it is known.
#[derive(Default)]
pub(crate) struct LazyCoverage {
    ready: Option<Coverage>,
    #[cfg(all(feature = "std", not(target_arch = "wasm32")))]
    building: Option<std::thread::JoinHandle<Coverage>>,
    /// Faces may have been added since `ready` was read.
    faces_added: bool,
    /// Text was shaped while reading, and lacks glyphs.
    missed: bool,
    by_char: HashMap<char, Arc<[fontdb::ID]>>,
}

impl LazyCoverage {
    const BY_CHAR_LIMIT: usize = 4096;

    pub(crate) fn database_changed(&mut self) {
        self.faces_added = true;
        self.by_char.clear();
    }

    /// Starts reading on a thread of its own, if nothing was read yet.
    #[cfg(all(feature = "std", not(target_arch = "wasm32")))]
    pub(crate) fn build_in_background(
        &mut self,
        db: &fontdb::Database,
        hold: impl FnOnce() + Send + 'static,
    ) {
        if self.ready.is_some() || self.building.is_some() {
            return;
        }
        let db = db.clone();
        self.building = std::thread::Builder::new()
            .name("font-coverage".into())
            .spawn(move || {
                hold();
                let mut coverage = Coverage::default();
                coverage.add(&db);
                coverage
            })
            .ok();
    }

    pub(crate) fn note_missed(&mut self) {
        self.missed = true;
    }

    /// See [`crate::FontSystem::poll_fallback`].
    pub(crate) fn poll(&mut self) -> Option<bool> {
        #[cfg(all(feature = "std", not(target_arch = "wasm32")))]
        if let Some(building) = &self.building {
            if !building.is_finished() {
                return None;
            }
            self.wait();
        }
        Some(core::mem::take(&mut self.missed))
    }

    #[cfg(all(feature = "std", not(target_arch = "wasm32")))]
    pub(crate) fn is_building(&self) -> bool {
        self.building.is_some()
    }

    /// Takes over what a background thread has read, waiting for it.
    #[cfg(all(feature = "std", not(target_arch = "wasm32")))]
    pub(crate) fn wait(&mut self) {
        if let Some(building) = self.building.take() {
            self.ready = building.join().ok();
            self.faces_added = true;
        }
    }

    /// The faces that have `c`. `None` while a background thread is still
    /// reading; this never waits for it. Without one, reads here and now.
    pub(crate) fn faces_with(
        &mut self,
        db: &fontdb::Database,
        c: char,
    ) -> Option<Arc<[fontdb::ID]>> {
        #[cfg(all(feature = "std", not(target_arch = "wasm32")))]
        if let Some(building) = &self.building {
            if !building.is_finished() {
                return None;
            }
            self.wait();
        }
        if self.ready.is_none() {
            self.faces_added = true;
        }
        let coverage = self.ready.get_or_insert_with(Coverage::default);
        if core::mem::take(&mut self.faces_added) {
            coverage.add(db);
            self.by_char.clear();
        }
        if self.by_char.len() >= Self::BY_CHAR_LIMIT {
            self.by_char.clear();
        }
        Some(
            self.by_char
                .entry(c)
                .or_insert_with(|| coverage.faces_with(c))
                .clone(),
        )
    }
}

#[cfg(all(test, feature = "std", not(target_arch = "wasm32")))]
mod tests {
    use crate::{Attrs, Buffer, Family, FontSystem, Metrics, Shaping};

    fn missing(font_system: &mut FontSystem) -> usize {
        let mut buffer = Buffer::new(font_system, Metrics::new(14.0, 20.0));
        let attrs = Attrs::new().family(Family::Name("Inter"));
        buffer.set_text("a\u{5d0}", &attrs, Shaping::Advanced, None);
        buffer.shape_until_scroll(font_system, false);
        let glyphs = buffer.layout_runs().flat_map(|run| run.glyphs.iter());
        glyphs.filter(|glyph| glyph.glyph_id == 0).count()
    }

    #[test]
    fn text_shaped_while_reading_is_reported_and_has_its_glyphs_after() {
        let mut db = fontdb::Database::new();
        for file in ["fonts/Inter-Regular.ttf", "fonts/NotoSansHebrew.ttf"] {
            db.load_font_file(file).unwrap();
        }
        let mut font_system =
            FontSystem::new_with_locale_and_db_and_fallback("en-US".into(), db, NoPresets);
        let (go, held) = std::sync::mpsc::channel::<()>();
        font_system.prepare_fallback_after(move || _ = held.recv());
        assert_eq!(missing(&mut font_system), 1);
        assert_eq!(font_system.poll_fallback(), None);

        drop(go);
        let missed = loop {
            match font_system.poll_fallback() {
                Some(missed) => break missed,
                None => std::thread::yield_now(),
            }
        };
        assert!(missed);
        assert_eq!(missing(&mut font_system), 0);
        // Reported once.
        assert_eq!(font_system.poll_fallback(), Some(false));
    }

    struct NoPresets;

    impl crate::Fallback for NoPresets {
        fn common_fallback(&self) -> &[&'static str] {
            &[]
        }
        fn forbidden_fallback(&self) -> &[&'static str] {
            &[]
        }
        fn script_fallback(&self, _: unicode_script::Script, _: &str) -> &[&'static str] {
            &[]
        }
    }
}
