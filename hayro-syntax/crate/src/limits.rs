//! Limits on what decoding a PDF's streams and images may allocate.
//!
//! A PDF's streams and images name their own sizes: a few kilobytes of
//! deflated zeros inflate to gigabytes, and an image dictionary may claim
//! any width and height. Decoding past these limits fails (the stream or
//! image is treated as undecodable) rather than allocating without bound.
//!
//! The limits are process-wide, so that an application can set them once
//! for every document it opens. JBIG2 images are also held to a budget of
//! memory for each decode (hayro-jbig2's patch 0001), which
//! [`set_max_image_pixels`] sets too; until it is called, hayro-jbig2's own
//! default (256 MiB) applies.

use core::sync::atomic::{AtomicU64, AtomicUsize, Ordering};

/// The default for [`max_decoded_stream`]: 256 MiB.
pub const DEFAULT_MAX_DECODED_STREAM: usize = 256 << 20;
/// The default for [`max_image_pixels`]: 100 million pixels (10,000 ×
/// 10,000), larger than an A3 page scanned at 600 dpi.
pub const DEFAULT_MAX_IMAGE_PIXELS: u64 = 100_000_000;

static MAX_DECODED_STREAM: AtomicUsize = AtomicUsize::new(DEFAULT_MAX_DECODED_STREAM);
static MAX_IMAGE_PIXELS: AtomicU64 = AtomicU64::new(DEFAULT_MAX_IMAGE_PIXELS);

/// The most bytes one filter of a stream may decode to.
pub fn max_decoded_stream() -> usize {
    MAX_DECODED_STREAM.load(Ordering::Relaxed)
}

/// Sets [`max_decoded_stream`] (at least 1 MiB).
pub fn set_max_decoded_stream(bytes: usize) {
    MAX_DECODED_STREAM.store(bytes.max(1 << 20), Ordering::Relaxed);
}

/// The most pixels (width × height) one image may have.
pub fn max_image_pixels() -> u64 {
    MAX_IMAGE_PIXELS.load(Ordering::Relaxed)
}

/// Sets [`max_image_pixels`] (at least one million).
///
/// JBIG2 decoding (hayro-jbig2's patch 0001) is held to four bytes a pixel
/// of it in all: what one JBIG2 image's decode may allocate, its symbol
/// dictionaries, regions and page bitmap together (a page bitmap takes an
/// eighth of a byte a pixel).
pub fn set_max_image_pixels(pixels: u64) {
    let pixels = pixels.max(1_000_000);
    MAX_IMAGE_PIXELS.store(pixels, Ordering::Relaxed);
    #[cfg(feature = "images")]
    hayro_jbig2::limits::set_max_decode_bytes(
        usize::try_from(pixels.saturating_mul(4)).unwrap_or(usize::MAX),
    );
}

/// Whether an image of `width` × `height` pixels is within
/// [`max_image_pixels`].
pub fn image_allowed(width: u32, height: u32) -> bool {
    u64::from(width)
        .checked_mul(u64::from(height))
        .is_some_and(|pixels| pixels <= max_image_pixels())
}

/// Whether an image of `width` × `height` pixels with `components` samples
/// each is within [`max_image_pixels`], counting each sample beyond the
/// fourth as more pixels: an image in a `DeviceN` space of 32 colorants takes
/// eight times the memory of an RGBA one.
pub fn image_samples_allowed(width: u32, height: u32, components: usize) -> bool {
    let Some(pixels) = u64::from(width).checked_mul(u64::from(height)) else {
        return false;
    };
    let components = components.max(1) as u64;
    let weighted = if components > 4 {
        pixels.checked_mul(components.div_ceil(4))
    } else {
        Some(pixels)
    };
    weighted.is_some_and(|p| p <= max_image_pixels())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn images_within_limits() {
        assert!(image_allowed(10_000, 10_000));
        assert!(!image_allowed(10_001, 10_000));
        assert!(!image_allowed(u32::MAX, u32::MAX));
        assert!(image_samples_allowed(10_000, 10_000, 4));
        assert!(!image_samples_allowed(10_000, 10_000, 5));
        assert!(image_samples_allowed(5_000, 5_000, 16));
    }

    #[cfg(feature = "images")]
    #[test]
    fn jbig2_follows_the_pixel_limit() {
        // The default again (other tests rely on it): four bytes a pixel.
        set_max_image_pixels(DEFAULT_MAX_IMAGE_PIXELS);
        assert_eq!(
            hayro_jbig2::limits::max_decode_bytes() as u64,
            DEFAULT_MAX_IMAGE_PIXELS * 4
        );
    }
}
