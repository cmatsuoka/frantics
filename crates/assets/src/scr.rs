//! `.SCR` scene-movie parsing/encoding.
//!
//! A record is a flagged `SCR:` container holding `DIM:` (width/height,
//! absent means 320×400) and a windowed-LZW `BIN:` pixel stream. The
//! decoded stream stores two 4-bpp palette indices per byte (high nibble
//! is the left pixel); this type expands it to one `u8` index per pixel.

use alloc::vec::Vec;

use crate::chunk::{self, Chunk};
use crate::lzw;
use crate::Error;

pub const DEFAULT_WIDTH: u16 = 320;
pub const DEFAULT_HEIGHT: u16 = 400;

/// Decoded 4-bpp scene image, row-major, one palette index (0..15) per pixel.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Scr {
    pub width: u16,
    pub height: u16,
    pub pixels: Vec<u8>,
}

impl Scr {
    /// Parse and decode a `.SCR` payload (dimensions remain format-agnostic;
    /// runtime support restrictions live above `antics-assets`).
    pub fn parse(payload: &[u8]) -> Result<Self, Error> {
        let chunks = chunk::parse(payload)?;
        let scr = chunk::find(&chunks, b"SCR:").ok_or(Error::InvalidFormat)?;
        if !scr.container {
            return Err(Error::InvalidFormat);
        }
        let children = scr.children()?;
        let (width, height) = match chunk::find(&children, b"DIM:") {
            Some(dim) => {
                if dim.container || dim.data.len() != 4 {
                    return Err(Error::InvalidFormat);
                }
                (
                    u16::from_le_bytes([dim.data[0], dim.data[1]]),
                    u16::from_le_bytes([dim.data[2], dim.data[3]]),
                )
            }
            None => (DEFAULT_WIDTH, DEFAULT_HEIGHT),
        };
        if width == 0 || height == 0 || width % 2 != 0 {
            return Err(Error::InvalidFormat);
        }
        let bin = chunk::find(&children, b"BIN:").ok_or(Error::InvalidFormat)?;
        if bin.container {
            return Err(Error::InvalidFormat);
        }
        let decoded = lzw::decode_stream(&bin.data)?;
        // The 4-bpp stream packs two pixels per byte, so odd widths have
        // no valid row layout in this format.
        let row_bytes = width as usize / 2;
        let expected = row_bytes
            .checked_mul(height as usize)
            .ok_or(Error::OutOfRange)?;
        if decoded.len() != expected {
            return Err(Error::InvalidFormat);
        }
        let mut pixels = Vec::with_capacity(expected * 2);
        for byte in decoded {
            // High nibble is the left pixel, low nibble the right pixel.
            pixels.push(byte >> 4);
            pixels.push(byte & 0x0F);
        }
        Ok(Self {
            width,
            height,
            pixels,
        })
    }

    /// Re-encode canonically (`DIM:` then `BIN:`), byte-identical for the
    /// shipped corpus when paired with the matching LZW encoder.
    pub fn encode(&self) -> Result<Vec<u8>, Error> {
        if self.width == 0 || self.height == 0 || self.width % 2 != 0 {
            return Err(Error::InvalidFormat);
        }
        let row_bytes = self.width as usize / 2;
        if self.pixels.len() != self.width as usize * self.height as usize {
            return Err(Error::InvalidFormat);
        }
        // A 4-bpp image has no room for indices past 15; reject them
        // instead of silently truncating (the editor path encodes here).
        if self.pixels.iter().any(|&index| index > 15) {
            return Err(Error::OutOfRange);
        }
        let mut raw = Vec::with_capacity(row_bytes * self.height as usize);
        for y in 0..self.height as usize {
            let row = &self.pixels[y * self.width as usize..(y + 1) * self.width as usize];
            for x in 0..row_bytes {
                // Re-pack two adjacent pixel indices into one 4-bpp byte.
                let high = row[2 * x];
                let low = row[2 * x + 1];
                raw.push((high << 4) | low);
            }
        }
        let bin = lzw::encode_stream(&raw);
        let mut dim = Vec::with_capacity(4);
        dim.extend_from_slice(&self.width.to_le_bytes());
        dim.extend_from_slice(&self.height.to_le_bytes());
        let children = [
            Chunk::new(*b"DIM:", false, dim),
            Chunk::new(*b"BIN:", false, bin),
        ];
        let inner = chunk::encode(&children);
        let top = [Chunk::new(*b"SCR:", true, inner)];
        Ok(chunk::encode(&top))
    }
}
