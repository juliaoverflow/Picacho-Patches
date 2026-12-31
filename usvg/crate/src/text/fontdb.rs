// Copyright 2024 the Resvg Authors
// SPDX-License-Identifier: Apache-2.0 OR MIT

use std::collections::HashMap;
use std::path::PathBuf;
use std::collections::hash_map::Entry;
use std::sync::{Arc, LazyLock, Mutex, PoisonError};

use fontdb::{Database, ID};
use svgtypes::FontFamily;

use super::{FontData, FontKey, FontResolver};
use crate::Font;

/// A [`FontResolver`] that selects fonts from a [`fontdb::Database`].
pub struct FontdbResolver {
    state: LazyLock<FontdbState, Box<dyn FnOnce() -> FontdbState + Send>>,
}

struct FontdbState {
    db: Arc<Database>,
    ids: Vec<ID>,
    keys: HashMap<ID, FontKey>,
    /// The characters of each face asked about, as ranges: looked up again
    /// for every character no font so far has, in every face.
    covered: Mutex<HashMap<ID, Box<[(u32, u32)]>>>,
    /// The data of each face loaded. Every SVG image inside an SVG has its
    /// own glyph caches and keeps the fonts it used: all of them share this.
    loaded: Mutex<HashMap<ID, FontData>>,
    /// The data of each file copied: its faces share it.
    files: Mutex<HashMap<PathBuf, Arc<dyn AsRef<[u8]> + Send + Sync>>>,
}

impl FontdbState {
    fn new(db: Arc<Database>) -> Self {
        let ids: Vec<ID> = db.faces().map(|face| face.id).collect();
        let keys = ids
            .iter()
            .enumerate()
            .map(|(i, id)| (*id, FontKey(i as u64)))
            .collect();
        Self {
            db,
            ids,
            keys,
            covered: Mutex::default(),
            loaded: Mutex::default(),
            files: Mutex::default(),
        }
    }

    /// Whether the face `id` has `c`. `None` once the budget is spent.
    fn has_char(&self, id: ID, c: char) -> Option<bool> {
        let mut covered = self.covered.lock().unwrap_or_else(PoisonError::into_inner);
        let ranges = match covered.entry(id) {
            Entry::Occupied(entry) => {
                crate::budget::work(2).then_some(())?;
                entry.into_mut()
            }
            // Reading a face's character map takes far longer than asking it.
            Entry::Vacant(entry) => {
                crate::budget::work(64).then_some(())?;
                entry.insert(coverage(&self.db, id))
            }
        };
        let c = u32::from(c);
        let after = ranges.partition_point(|&(first, _)| first <= c);
        Some(after > 0 && c <= ranges[after - 1].1)
    }

    fn copied(&self, id: ID) -> Option<FontData> {
        self.db
            .with_face_data(id, |data, index| {
                crate::budget::work(data.len() as u64 / 64).then(|| FontData {
                    data: Arc::new(data.to_vec()),
                    index,
                })
            })
            .flatten()
    }

    fn id(&self, key: FontKey) -> Option<ID> {
        self.ids.get(usize::try_from(key.0).ok()?).copied()
    }
}

impl FontdbResolver {
    /// Creates a resolver whose database is created by `load` when text first
    /// needs a font.
    ///
    /// If `load` panics, every later use of the resolver panics as well.
    pub fn new<D: Into<Arc<Database>>>(load: impl FnOnce() -> D + Send + 'static) -> Self {
        Self {
            state: LazyLock::new(Box::new(move || FontdbState::new(load().into()))),
        }
    }

    /// Creates a resolver that loads the system fonts when text first needs a
    /// font.
    #[cfg(feature = "system-fonts")]
    pub fn system() -> Self {
        Self::new(|| {
            let mut db = Database::new();
            db.load_system_fonts();
            db
        })
    }
}

impl Default for FontdbResolver {
    fn default() -> Self {
        Self::new(Database::new)
    }
}

impl std::fmt::Debug for FontdbResolver {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("FontdbResolver { .. }")
    }
}

impl FontResolver for FontdbResolver {
    fn select_font(&self, font: &Font) -> Option<FontKey> {
        let state = &*self.state;

        let mut name_list = Vec::new();
        for family in &font.families {
            name_list.push(match family {
                FontFamily::Serif => fontdb::Family::Serif,
                FontFamily::SansSerif => fontdb::Family::SansSerif,
                FontFamily::Cursive => fontdb::Family::Cursive,
                FontFamily::Fantasy => fontdb::Family::Fantasy,
                FontFamily::Monospace => fontdb::Family::Monospace,
                FontFamily::Named(s) => fontdb::Family::Name(s),
            });
        }

        // Use the default font as fallback.
        name_list.push(fontdb::Family::Serif);

        // Each name is compared with every face's.
        let compared = (name_list.len() as u64).saturating_mul(1 + state.ids.len() as u64 / 64);
        if !crate::budget::work(compared) {
            return None;
        }

        let query = fontdb::Query {
            families: &name_list,
            weight: fontdb::Weight(font.weight),
            stretch: font.stretch.into(),
            style: font.style.into(),
        };

        state
            .db
            .query(&query)
            .and_then(|id| state.keys.get(&id).copied())
    }

    fn select_fallback(&self, c: char, _: &Font, used: &[FontKey]) -> Option<FontKey> {
        let state = &*self.state;
        let base_face = state.db.face(state.id(*used.first()?)?)?;

        for (i, face) in state.db.faces().enumerate() {
            let key = FontKey(i as u64);
            if used.contains(&key) {
                continue;
            }

            if base_face.style != face.style
                && base_face.weight != face.weight
                && base_face.stretch != face.stretch
            {
                continue;
            }

            if !state.has_char(face.id, c)? {
                continue;
            }

            let base_family = base_face
                .families
                .iter()
                .find(|f| f.1 == fontdb::Language::English_UnitedStates)
                .unwrap_or(&base_face.families[0]);

            let new_family = face
                .families
                .iter()
                .find(|f| f.1 == fontdb::Language::English_UnitedStates)
                .unwrap_or(&face.families[0]);

            log::warn!("Fallback from {} to {}.", base_family.0, new_family.0);
            return Some(key);
        }

        None
    }

    fn load(&self, key: FontKey) -> Option<FontData> {
        let state = &*self.state;
        let id = state.id(key)?;

        let mut loaded = state.loaded.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(data) = loaded.get(&id) {
            return Some(data.clone());
        }

        // Share the font data if it is already in memory, otherwise copy it.
        let data = match state.db.face_source(id)? {
            (fontdb::Source::Binary(data), index) => Some(FontData { data, index }),
            #[cfg(feature = "memmap-fonts")]
            (fontdb::Source::SharedFile(_, data), index) => Some(FontData { data, index }),
            #[allow(unreachable_patterns)]
            (fontdb::Source::File(path), index) => {
                let mut files = state.files.lock().unwrap_or_else(PoisonError::into_inner);
                match files.get(&path) {
                    Some(data) => Some(FontData {
                        data: data.clone(),
                        index,
                    }),
                    None => {
                        let data = state.copied(id);
                        if let Some(data) = &data {
                            files.insert(path, data.data.clone());
                        }
                        data
                    }
                }
            }
            #[allow(unreachable_patterns)]
            _ => state.copied(id),
        }?;
        loaded.insert(id, data.clone());
        Some(data)
    }
}

#[inline(never)]
fn coverage(fontdb: &Database, id: ID) -> Box<[(u32, u32)]> {
    // Unlike for the main fonts where we use skrifa's owned font abstraction,
    // here we just call `with_face_data` so we don't need to call `to_vec`
    // for all fallback fonts.
    let mut mapped = fontdb
        .with_face_data(id, |data, face_index| {
            let font = skrifa::FontRef::from_index(data, face_index).ok()?;
            let charmap = skrifa::charmap::Charmap::new(&font);
            let mapped = charmap.mappings().filter(|(_, glyph)| glyph.to_u32() != 0);
            // No more than there are characters, however the map is written.
            Some(mapped.map(|(c, _)| c).take(0x11_0000).collect::<Vec<u32>>())
        })
        .flatten()
        .unwrap_or_default();
    mapped.sort_unstable();
    let mut ranges: Vec<(u32, u32)> = Vec::new();
    for c in mapped {
        match ranges.last_mut() {
            Some(range) if c <= range.1.saturating_add(1) => range.1 = range.1.max(c),
            _ => ranges.push((c, c)),
        }
    }
    ranges.into_boxed_slice()
}
