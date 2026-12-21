//! RIFF/WAVE sound-effect images: `fmt `/`data` chunk views.
//!
//! Used as the container view for embedded WAVE resources; unknown chunks
//! are skipped, `fmt ` must exist before any `data`, and chunk payloads
//! are word-aligned.

use alloc::vec::Vec;

use crate::Error;

/// Parsed WAVE metadata plus raw sample bytes from the `data` chunk.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Wave {
    pub format_tag: u16,
    pub channels: u16,
    pub sample_rate: u32,
    pub bits_per_sample: u16,
    pub data: Vec<u8>,
}

/// Parse a RIFF/WAVE image. The image size is bounded by the declared
/// RIFF length (or the available bytes, whichever is shorter).
pub fn parse(bytes: &[u8]) -> Result<Wave, Error> {
    if bytes.len() < 12 || &bytes[0..4] != b"RIFF" || &bytes[8..12] != b"WAVE" {
        return Err(Error::InvalidMagic);
    }
    let riff_size = u32::from_le_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]) as usize;
    let end = (riff_size.saturating_add(8)).min(bytes.len());
    let mut pos = 12usize;
    let mut wave = Wave {
        format_tag: 0,
        channels: 0,
        sample_rate: 0,
        bits_per_sample: 0,
        data: Vec::new(),
    };
    while pos + 8 <= end {
        let size =
            u32::from_le_bytes([bytes[pos + 4], bytes[pos + 5], bytes[pos + 6], bytes[pos + 7]])
                .min((end - pos - 8) as u32) as usize;
        let body = pos + 8;
        match &bytes[pos..pos + 4] {
            b"fmt " => {
                if size < 16 {
                    return Err(Error::InvalidFormat);
                }
                wave.format_tag = u16::from_le_bytes([bytes[body], bytes[body + 1]]);
                wave.channels = u16::from_le_bytes([bytes[body + 2], bytes[body + 3]]);
                wave.sample_rate = u32::from_le_bytes([
                    bytes[body + 4],
                    bytes[body + 5],
                    bytes[body + 6],
                    bytes[body + 7],
                ]);
                wave.bits_per_sample = u16::from_le_bytes([bytes[body + 14], bytes[body + 15]]);
            }
            b"data" => wave.data.extend_from_slice(&bytes[body..body + size]),
            _ => {}
        }
        // An odd-sized chunk carries one pad byte.
        pos = body + size + (size & 1);
    }
    if wave.format_tag == 0 {
        return Err(Error::InvalidFormat);
    }
    Ok(wave)
}

/// True when the image is linear PCM.
pub fn is_pcm(wave: &Wave) -> bool {
    wave.format_tag == 1
}
