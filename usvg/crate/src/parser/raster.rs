// SPDX-License-Identifier: Apache-2.0 OR MIT

//! Picacho patch: a picture is decoded anew each time it is drawn, so a tree
//! holds only one whose decoding takes what its size and its data say.

use std::sync::Arc;

use crate::ImageKind;

/// `kind` as a tree under a budget holds it: a PNG with only the chunks that
/// make its pixels, a GIF only if its first frame fits its canvas.
pub(crate) fn plain(kind: ImageKind) -> Option<ImageKind> {
    match kind {
        ImageKind::PNG(data) => Some(ImageKind::PNG(png(data))),
        ImageKind::GIF(data) => fits(&data).then_some(ImageKind::GIF(data)),
        other => Some(other),
    }
}

/// Without the chunks no pixel comes from: a colour profile or a text, which
/// a decoder may inflate to many times the file.
fn png(data: Arc<Vec<u8>>) -> Arc<Vec<u8>> {
    const SIGNATURE: &[u8] = b"\x89PNG\r\n\x1a\n";
    if !data.starts_with(SIGNATURE) {
        return data;
    }
    let mut kept = SIGNATURE.to_vec();
    let mut at = SIGNATURE.len();
    while let Some(head) = data.get(at..at + 8) {
        let length = u32::from_be_bytes([head[0], head[1], head[2], head[3]]) as usize;
        // The last chunk may be cut short: left to the decoder.
        let end = at.saturating_add(length).saturating_add(12).min(data.len());
        if matches!(&head[4..], b"IHDR" | b"PLTE" | b"tRNS" | b"IDAT" | b"IEND") {
            kept.extend_from_slice(&data[at..end]);
        }
        if &head[4..] == b"IEND" {
            break;
        }
        at = end;
    }
    if kept.len() == data.len() {
        return data;
    }
    Arc::new(kept)
}

/// Whether the first frame of a GIF, the one drawn, is no larger than the
/// canvas, whose size is the one charged.
fn fits(data: &[u8]) -> bool {
    let byte = |at: usize| data.get(at).copied();
    let side = |at: usize| Some(u32::from(u16::from_le_bytes([byte(at)?, byte(at + 1)?])));
    let first_fits = || {
        let flags = byte(10)?;
        let colors = if flags & 0x80 != 0 {
            3usize << ((flags & 7) + 1)
        } else {
            0
        };
        let mut at = 13 + colors;
        // Extensions before the first frame.
        while byte(at)? == 0x21 {
            at += 2;
            loop {
                let length = usize::from(byte(at)?);
                at += 1 + length;
                if length == 0 {
                    break;
                }
            }
        }
        if byte(at)? != 0x2C {
            return None;
        }
        Some(side(at + 5)? <= side(6)? && side(at + 7)? <= side(8)?)
    };
    // One without a frame draws nothing.
    first_fits().unwrap_or(true)
}
