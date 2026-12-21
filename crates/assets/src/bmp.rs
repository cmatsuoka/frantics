//! `.BMP` bitmap/gag-sprite records: multi-part 4-bit asset sets.
//!
//! `INF:` (the payload's first chunk) gives `N` frame dimensions planar
//! (all widths, then all heights); `BIN:` is one LZW stream holding the
//! N sub-images concatenated in `INF:` order; the optional `VGA:` child
//! overlays a separately encoded plane of the identical packed size.

use alloc::vec;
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
        let chunks = chunk::parse(payload)?;
        let bmp = chunk::find(&chunks, b"BMP:").ok_or(Error::InvalidFormat)?;
        if !bmp.container {
            return Err(Error::InvalidFormat);
        }
        let children = bmp.children()?;
        let (inf, bin) = match (children.first(), children.get(1)) {
            (Some(inf), Some(bin)) if &inf.tag == b"INF:" => (inf, bin),
            _ => return Err(Error::InvalidFormat),
        };
        if inf.container || bin.container || &bin.tag != b"BIN:" {
            return Err(Error::InvalidFormat);
        }
        if inf.data.len() < 2 {
            return Err(Error::Truncated);
        }
        let count = u16::from_le_bytes([inf.data[0], inf.data[1]]) as usize;
        if inf.data.len() != 2 + 4 * count {
            return Err(Error::InvalidFormat);
        }
        let mut widths = vec![0u16; count];
        let mut heights = vec![0u16; count];
        for i in 0..count {
            widths[i] = u16::from_le_bytes([inf.data[2 + 2 * i], inf.data[3 + 2 * i]]);
            heights[i] = u16::from_le_bytes([
                inf.data[2 + 2 * count + 2 * i],
                inf.data[3 + 2 * count + 2 * i],
            ]);
        }
        // Frames pack two 4-bpp pixels per byte; odd widths would have no
        // valid row layout.
        for (&width, &height) in widths.iter().zip(heights.iter()) {
            if width == 0 || width % 2 != 0 || height == 0 {
                return Err(Error::InvalidFormat);
            }
        }
        let expected = total_packed_bytes(&widths, &heights)?;
        let decoded = lzw::decode_stream(&bin.data)?;
        if decoded.len() != expected {
            return Err(Error::InvalidFormat);
        }
        let mut frames = Vec::with_capacity(count);
        let mut offset = 0usize;
        for i in 0..count {
            let span = widths[i] as usize / 2 * heights[i] as usize;
            frames.push(Frame {
                width: widths[i],
                height: heights[i],
                pixels: expand_nibbles(&decoded[offset..offset + span]),
            });
            offset += span;
        }
        let mut overlay = None;
        if children.len() > 2 {
            // The `VGA:` plane decodes to the same packed length as `BIN:`.
            if children.len() > 3 || &children[2].tag != b"VGA:" || children[2].container {
                return Err(Error::InvalidFormat);
            }
            let plane = lzw::decode_stream(&children[2].data)?;
            if plane.len() != expected {
                return Err(Error::InvalidFormat);
            }
            overlay = Some(plane);
        }
        Ok(Self { frames, overlay })
    }
}

fn total_packed_bytes(widths: &[u16], heights: &[u16]) -> Result<usize, Error> {
    let mut total = 0usize;
    for i in 0..widths.len() {
        total = total
            .checked_add(widths[i] as usize / 2 * heights[i] as usize)
            .ok_or(Error::OutOfRange)?;
    }
    Ok(total)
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
