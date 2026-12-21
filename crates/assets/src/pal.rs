//! `.PAL` archive record parsing/encoding.
//!
//! Records hold the full 256-entry VGA palette as 6-bit RGB components in
//! a `PAL:` container wrapping one leaf `VGA:` chunk.

use alloc::vec::Vec;

use crate::chunk::{self, Chunk};
use crate::Error;

pub const ENTRIES: usize = 256;
pub const VGA_LEN: usize = ENTRIES * 3;
pub const PALETTE16_ENTRIES: usize = 16;

/// 256 entries of stored 6-bit `(r, g, b)` components.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Palette {
    pub entries: [[u8; 3]; ENTRIES],
}

/// Expand a 6-bit VGA component through the runtime's fixed 64-entry ramp:
/// `i * 4` below 63, and full `255` at 63.
fn expand_component(value: u8) -> u8 {
    if value >= 63 {
        255
    } else {
        value << 2
    }
}

impl Palette {
    /// Parse a `.PAL` record payload (`PAL:` container → `VGA:` leaf, 768 bytes).
    pub fn parse(payload: &[u8]) -> Result<Self, Error> {
        let chunks = chunk::parse(payload)?;
        let pal = chunk::find(&chunks, b"PAL:").ok_or(Error::InvalidFormat)?;
        if !pal.container {
            return Err(Error::InvalidFormat);
        }
        let children = pal.children()?;
        let vga = chunk::find(&children, b"VGA:").ok_or(Error::InvalidFormat)?;
        if vga.container || vga.data.len() != VGA_LEN {
            return Err(Error::InvalidFormat);
        }
        let mut entries = [[0u8; 3]; ENTRIES];
        for (i, entry) in entries.iter_mut().enumerate() {
            entry[0] = vga.data[3 * i];
            entry[1] = vga.data[3 * i + 1];
            entry[2] = vga.data[3 * i + 2];
        }
        Ok(Self { entries })
    }

    /// Encode as canonical `PAL:` container with one `VGA:` leaf.
    pub fn encode(&self) -> Vec<u8> {
        let mut vga = Vec::with_capacity(VGA_LEN);
        for entry in &self.entries {
            vga.extend_from_slice(entry);
        }
        let children = [Chunk::new(*b"VGA:", false, vga)];
        let inner = chunk::encode(&children);
        let top = [Chunk::new(*b"PAL:", true, inner)];
        chunk::encode(&top)
    }

    /// First 16 entries expanded to 8-bit RGB for the runtime display mode.
    pub fn rgb16(&self) -> [[u8; 3]; PALETTE16_ENTRIES] {
        let mut out = [[0u8; 3]; PALETTE16_ENTRIES];
        for (dst, src) in out.iter_mut().zip(self.entries[..PALETTE16_ENTRIES].iter()) {
            dst[0] = expand_component(src[0]);
            dst[1] = expand_component(src[1]);
            dst[2] = expand_component(src[2]);
        }
        out
    }

    /// All 256 entries expanded to 8-bit RGB (editor/export helper).
    pub fn rgb256(&self) -> Vec<[u8; 3]> {
        self.entries
            .iter()
            .map(|entry| [expand_component(entry[0]), expand_component(entry[1]), expand_component(entry[2])])
            .collect()
    }
}
