//! A limit on the memory one decode may take (Picacho patch 0001).
//!
//! A JBIG2 stream names the sizes of its bitmaps: each region, symbol,
//! pattern and gray-scale image, and the page. Each is at most 65,535 ×
//! 65,535 pixels (half a gigabyte), but many of them, or symbol dictionaries
//! exporting copies of one another's symbols, can add up to far more.
//! Every bitmap (and gray-scale value array) a decode allocates is charged
//! to a budget of [`max_decode_bytes`]: past it, the decode fails with
//! [`OverflowError::MemoryLimit`](crate::OverflowError::MemoryLimit) rather
//! than allocating on.
//!
//! The budget is counted per decode: [`Globals::new`](crate::Globals::new),
//! and [`Page::decode`](crate::Page::decode) (with the file's globals, if they
//! are decoded then). What is charged isn't given back as bitmaps are freed,
//! so the budget bounds everything a decode allocates, not only what it holds
//! at once. Without the `std` feature (no thread-local storage) each
//! allocation is held to the limit on its own.
//!
//! The limit is process-wide, so that an application sets it once.

use crate::error::{OverflowError, Result};
use core::sync::atomic::{AtomicUsize, Ordering};

/// The default for [`max_decode_bytes`]: 256 MiB.
pub const DEFAULT_MAX_DECODE_BYTES: usize = 256 << 20;

/// The least [`set_max_decode_bytes`] accepts: 1 MiB.
pub const MIN_MAX_DECODE_BYTES: usize = 1 << 20;

static MAX_DECODE_BYTES: AtomicUsize = AtomicUsize::new(DEFAULT_MAX_DECODE_BYTES);

/// The most bytes of bitmaps one decode may allocate.
pub fn max_decode_bytes() -> usize {
    MAX_DECODE_BYTES.load(Ordering::Relaxed)
}

/// Sets [`max_decode_bytes`] (at least [`MIN_MAX_DECODE_BYTES`]).
pub fn set_max_decode_bytes(bytes: usize) {
    MAX_DECODE_BYTES.store(bytes.max(MIN_MAX_DECODE_BYTES), Ordering::Relaxed);
}

#[cfg(feature = "std")]
std::thread_local! {
    /// The bytes charged to the decode running on this thread, if one is.
    static SPENT: core::cell::Cell<Option<usize>> = const { core::cell::Cell::new(None) };
}

/// A decode's budget, from when it is made to when it is dropped. One made
/// while another is alive (globals decoded for a page) shares its budget.
pub(crate) struct Budget {
    #[cfg(feature = "std")]
    outermost: bool,
}

impl Budget {
    pub(crate) fn start() -> Self {
        #[cfg(feature = "std")]
        {
            let outermost = SPENT.with(|spent| {
                if spent.get().is_none() {
                    spent.set(Some(0));
                    true
                } else {
                    false
                }
            });
            Self { outermost }
        }
        #[cfg(not(feature = "std"))]
        {
            Self {}
        }
    }
}

impl Drop for Budget {
    fn drop(&mut self) {
        #[cfg(feature = "std")]
        if self.outermost {
            SPENT.with(|spent| spent.set(None));
        }
    }
}

/// Charges `bytes` to the running decode's budget (or, outside one, holds
/// them to the limit on their own): an error past [`max_decode_bytes`].
pub(crate) fn charge(bytes: usize) -> Result<()> {
    let max = max_decode_bytes();
    if bytes > max {
        return Err(OverflowError::MemoryLimit.into());
    }
    #[cfg(feature = "std")]
    {
        let within = SPENT.with(|spent| match spent.get() {
            Some(so_far) => match so_far.checked_add(bytes) {
                Some(total) if total <= max => {
                    spent.set(Some(total));
                    true
                }
                _ => false,
            },
            None => true,
        });
        if !within {
            return Err(OverflowError::MemoryLimit.into());
        }
    }
    Ok(())
}

/// Charges `count` elements of `T`.
pub(crate) fn charge_elements<T>(count: usize) -> Result<()> {
    charge(
        count
            .checked_mul(size_of::<T>())
            .ok_or(OverflowError::MemoryLimit)?,
    )
}

#[cfg(all(test, feature = "std"))]
mod tests {
    use super::*;
    use std::sync::Mutex;

    /// The limit is process-wide: tests that change it, or rely on its
    /// default, take turns.
    static LIMIT: Mutex<()> = Mutex::new(());

    /// Decodes every page of `data` with the limit at `bytes` (below the
    /// least the setter takes, as the streams are small).
    fn decode_with_limit(data: &[u8], bytes: usize) -> Result<()> {
        struct Discard;
        impl crate::Decoder for Discard {
            fn push_pixel(&mut self, _: bool) {}
            fn push_pixel_chunk(&mut self, _: bool, _: u32) {}
            fn next_line(&mut self) {}
        }
        MAX_DECODE_BYTES.store(bytes, Ordering::Relaxed);
        let result = (|| {
            let file = crate::File::new(data, &crate::DecodeSettings::default())?;
            for page in file.pages() {
                page.decode(&mut Discard)?;
            }
            Ok(())
        })();
        MAX_DECODE_BYTES.store(DEFAULT_MAX_DECODE_BYTES, Ordering::Relaxed);
        result
    }

    /// Streams from hayro's own test suite (hayro-jbig2/tests/streams),
    /// made to need more memory than their size suggests.
    #[test]
    fn streams_are_held_to_the_limit() {
        let _turn = LIMIT.lock().unwrap_or_else(|e| e.into_inner());
        let over = Err(crate::DecodeError::Overflow(OverflowError::MemoryLimit));
        for (name, data) in [
            ("halftone grid", &include_bytes!("../tests/streams/memory_halftone_grid.jbig2")[..]),
            ("immediate regions", include_bytes!("../tests/streams/memory_immediate_regions.jbig2")),
            ("intermediate regions", include_bytes!("../tests/streams/memory_intermediate_regions.jbig2")),
            ("page", include_bytes!("../tests/streams/memory_page.jbig2")),
            ("many symbols", include_bytes!("../tests/streams/memory_symbol_dictionary_many_symbols.jbig2")),
        ] {
            assert!(decode_with_limit(data, DEFAULT_MAX_DECODE_BYTES).is_ok(), "{name}");
            assert_eq!(decode_with_limit(data, 8192), over, "{name}");
        }
        // An ordinary stream fits in a small limit.
        let symbol = include_bytes!("../tests/streams/symbol.jbig2");
        assert!(decode_with_limit(symbol, 1 << 20).is_ok());
    }

    /// Symbol dictionaries of empty height classes, or of export runs of
    /// length 0, never ended: they are now errors.
    #[test]
    fn empty_classes_and_runs_end() {
        let _turn = LIMIT.lock().unwrap_or_else(|e| e.into_inner());
        for data in [
            &include_bytes!("../tests/streams/malformed_symbol_dictionary_empty_height_classes.jbig2")[..],
            include_bytes!("../tests/streams/malformed_symbol_dictionary_empty_export_runs.jbig2"),
        ] {
            assert_eq!(
                decode_with_limit(data, DEFAULT_MAX_DECODE_BYTES),
                Err(crate::DecodeError::Symbol(crate::SymbolError::Invalid))
            );
        }
    }

    #[test]
    fn a_decode_is_held_to_its_budget() {
        let _turn = LIMIT.lock().unwrap_or_else(|e| e.into_inner());
        let max = max_decode_bytes();
        {
            let _budget = Budget::start();
            assert!(charge(max / 2).is_ok());
            {
                // Nested: the same budget.
                let _inner = Budget::start();
                assert!(charge(max / 2).is_ok());
            }
            assert!(charge(max / 2 + 1).is_err());
        }
        // A new decode, a new budget.
        let _budget = Budget::start();
        assert!(charge(max / 2).is_ok());
        assert!(charge(max + 1).is_err());
    }

    #[test]
    fn bitmaps_are_charged() {
        let _turn = LIMIT.lock().unwrap_or_else(|e| e.into_inner());
        use crate::bitmap::Bitmap;
        // Half a gigabyte: over the default limit on its own.
        assert!(Bitmap::new(65_535, 65_535).is_err());
        // 2 MiB each, freed at once: the budget counts what was allocated,
        // not what is held.
        let small = Bitmap::new(8, 8).unwrap();
        let _budget = Budget::start();
        let fit = max_decode_bytes() / (4096 * 4096 / 8);
        for _ in 0..fit {
            assert!(Bitmap::new(4096, 4096).is_ok());
        }
        let over = Bitmap::new(4096, 4096).unwrap_err();
        assert_eq!(over, crate::DecodeError::Overflow(OverflowError::MemoryLimit));
        // Copies are charged too.
        assert!(small.try_clone().is_err());
    }
}
