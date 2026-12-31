//! `.BMP` bitmap/gag-sprite records: multi-part 4-bit asset sets.
//!
//! `INF:` (the payload's first chunk) gives `N` frame dimensions planar
//! (all widths, then all heights); `BIN:` is one LZW stream holding the
//! N sub-images concatenated in `INF:` order; the optional `VGA:` child
//! overlays a separately encoded plane of the identical packed size.

use alloc::vec::Vec;

use crate::chunk::{self, Chunk};
use crate::lzw;
use crate::Error;

pub const OVERLAY_RECORDS: [&str; 2] = ["MJTELE.BMP", "JOHNWALK.BMP"];

/// One decoded sub-image of a bitmap set, one palette index (0..15) per
/// pixel, row-major from the top-left.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Frame {
    pub width: u16,
    pub height: u16,
    pub pixels: Vec<u8>,
}

/// A decoded bitmap set with frames in `INF:` order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BitmapSet {
    pub frames: Vec<Frame>,
    /// Decoded `VGA:` overlay plane (packed 4-bpp bytes), when present.
    pub overlay: Option<Vec<u8>>,
}

impl BitmapSet {
    /// Parse a `.BMP` payload: validate the container and `INF:` layout,
    /// decode `BIN:` (and `VGA:` when present) into per-pixel indices.
    pub fn parse(payload: &[u8]) -> Result<Self, Error> {
        let (tag, container, children, _) = chunk::split(payload)?;
        if &tag != b"BMP:" || !container {
            return Err(Error::InvalidFormat);
        }
        let (tag, container, inf, used) = chunk::split(children)?;
        if &tag != b"INF:" || container {
            return Err(Error::InvalidFormat);
        }
        let dims = inf_dims(inf)?;
        let rest = &children[used..];
        let (tag, container, bin, used) = chunk::split(rest)?;
        if &tag != b"BIN:" || container {
            return Err(Error::InvalidFormat);
        }
        let rest = &rest[used..];
        let overlay = if rest.is_empty() {
            None
        } else {
            let (tag, container, plane, used) = chunk::split(rest)?;
            if &tag != b"VGA:" || container || used != rest.len() {
                return Err(Error::InvalidFormat);
            }
            Some(plane)
        };
        let mut expected = 0usize;
        for &(width, height) in &dims {
            expected = expected
                .checked_add(width as usize / 2 * height as usize)
                .ok_or(Error::OutOfRange)?;
        }
        let decoded = lzw::decode_stream(bin)?;
        if decoded.len() != expected {
            return Err(Error::InvalidFormat);
        }
        let mut frames = Vec::with_capacity(dims.len());
        let mut offset = 0usize;
        for &(width, height) in &dims {
            let span = width as usize / 2 * height as usize;
            frames.push(Frame {
                width,
                height,
                pixels: expand_nibbles(&decoded[offset..offset + span]),
            });
            offset += span;
        }
        let overlay = match overlay {
            Some(plane) => {
                // The `VGA:` plane decodes to the same packed length as
                // `BIN:`.
                let decoded = lzw::decode_stream(plane)?;
                if decoded.len() != expected {
                    return Err(Error::InvalidFormat);
                }
                Some(decoded)
            }
            None => None,
        };
        Ok(Self { frames, overlay })
    }
}

/// Validates an `INF:` payload and returns the frame dimensions in
/// `INF:` order.
fn inf_dims(inf: &[u8]) -> Result<Vec<(u16, u16)>, Error> {
    if inf.len() < 2 {
        return Err(Error::Truncated);
    }
    let count = u16::from_le_bytes([inf[0], inf[1]]) as usize;
    if inf.len() != 2 + 4 * count {
        return Err(Error::InvalidFormat);
    }
    let (widths, heights) = inf[2..].split_at(2 * count);
    let mut dims = Vec::with_capacity(count);
    for (width, height) in widths.chunks_exact(2).zip(heights.chunks_exact(2)) {
        let width = u16::from_le_bytes([width[0], width[1]]);
        let height = u16::from_le_bytes([height[0], height[1]]);
        // Frames pack two 4-bpp pixels per byte; odd widths would have no
        // valid row layout.
        if width == 0 || width % 2 != 0 || height == 0 {
            return Err(Error::InvalidFormat);
        }
        dims.push((width, height));
    }
    Ok(dims)
}

/// Reads only the frame dimensions of a `.BMP` payload, without decoding
/// pixel data. Uses the same [`chunk::split`] framing and [`inf_dims`]
/// validation as the loader; it just stops after the `BIN:` sibling
/// instead of continuing into the overlay plane.
pub fn frame_dims(payload: &[u8]) -> Result<Vec<(u16, u16)>, Error> {
    let (tag, container, children, _) = chunk::split(payload)?;
    if &tag != b"BMP:" || !container {
        return Err(Error::InvalidFormat);
    }
    let (tag, container, inf, used) = chunk::split(children)?;
    if &tag != b"INF:" || container {
        return Err(Error::InvalidFormat);
    }
    let dims = inf_dims(inf)?;
    let (tag, container, _, _) = chunk::split(&children[used..])?;
    if &tag != b"BIN:" || container {
        return Err(Error::InvalidFormat);
    }
    Ok(dims)
}

fn expand_nibbles(packed: &[u8]) -> Vec<u8> {
    let mut pixels = Vec::with_capacity(packed.len() * 2);
    for &byte in packed {
        // High nibble is the left pixel, low nibble the right pixel.
        pixels.push(byte >> 4);
        pixels.push(byte & 0x0F);
    }
    pixels
}

/// Parse a `.BMP` payload's top-level chunk list (helper for editors).
pub fn chunks_of(payload: &[u8]) -> Result<Vec<Chunk>, Error> {
    chunk::parse(payload)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn corpus_payload(name: &str) -> Vec<u8> {
        let map = crate::corpus::read("RESOURCE.MAP");
        let data = crate::corpus::read("RESOURCE.001");
        let archive = crate::archive::Archive::parse(&map, &data).unwrap();
        archive.get(name).unwrap().payload.clone()
    }

    #[test]
    fn frame_dims_matches_the_full_parse() {
        for name in ["BACKGRND.BMP", "JOHNWALK.BMP", "HOLIDAY.BMP", "MRAFT.BMP"] {
            let payload = corpus_payload(name);
            let fast = frame_dims(&payload).unwrap();
            let full = BitmapSet::parse(&payload).unwrap();
            let slow: Vec<(u16, u16)> = full
                .frames
                .iter()
                .map(|frame| (frame.width, frame.height))
                .collect();
            assert_eq!(fast, slow, "dims mismatch for {name}");
        }
    }

    #[test]
    fn frame_dims_rejects_malformed_payloads() {
        assert_eq!(frame_dims(&[]), Err(Error::Truncated));
        assert_eq!(frame_dims(b"XXXX\x00\x00\x00\x00"), Err(Error::InvalidFormat));
        assert_eq!(
            frame_dims(b"BMP:\x00\x00\x00\x00"),
            Err(Error::InvalidFormat),
            "a non-container BMP is rejected"
        );
    }
}
