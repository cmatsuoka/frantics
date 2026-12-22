//! RIFF/WAVE sound-effect images: `fmt `/`data` chunk views.
//!
//! Used as the container view for embedded WAVE resources; unknown chunks
//! are skipped and payloads are word-aligned. Chunks may appear in any
//! order: format metadata is considered present when an actual `fmt `
//! chunk was seen (regardless of its format tag), a second `fmt ` chunk
//! is rejected, and multiple `data` chunks are concatenated in order.
//! An unknown chunk whose declared payload runs past the bound ends the
//! walk and whatever was parsed before it is returned.

use alloc::vec::Vec;

use crate::Error;

/// Parsed WAVE metadata plus raw sample bytes from the `data` chunks.
///
/// A zero sample rate or bits-per-sample value is kept as-is: the
/// original engine tolerates those values.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Wave {
    pub format_tag: u16,
    pub channels: u16,
    pub sample_rate: u32,
    pub bits_per_sample: u16,
    pub data: Vec<u8>,
}

/// Parse a RIFF/WAVE image. The image size is bounded by the declared
/// RIFF length (or the available bytes, whichever is shorter); a header
/// shorter than 12 bytes or a `fmt `/`data` chunk whose declared payload
/// runs past that bound is [`Error::Truncated`], never clamped.
pub fn parse(bytes: &[u8]) -> Result<Wave, Error> {
    if bytes.len() < 12 {
        return Err(Error::Truncated);
    }
    if &bytes[0..4] != b"RIFF" || &bytes[8..12] != b"WAVE" {
        return Err(Error::InvalidMagic);
    }
    let riff_size = u32::from_le_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]) as usize;
    let bound = riff_size.saturating_add(8).min(bytes.len());
    let mut pos = 12usize;
    let mut fmt_seen = false;
    let mut wave = Wave {
        format_tag: 0,
        channels: 0,
        sample_rate: 0,
        bits_per_sample: 0,
        data: Vec::new(),
    };
    while let Some(header_end) = pos.checked_add(8) {
        if header_end > bound {
            break;
        }
        let size = u32::from_le_bytes([
            bytes[pos + 4],
            bytes[pos + 5],
            bytes[pos + 6],
            bytes[pos + 7],
        ]) as usize;
        let body = header_end;
        match &bytes[pos..pos + 4] {
            b"fmt " => {
                if size < 16 || fmt_seen {
                    return Err(Error::InvalidFormat);
                }
                let fmt_end = body.checked_add(size).ok_or(Error::Truncated)?;
                if fmt_end > bound {
                    return Err(Error::Truncated);
                }
                fmt_seen = true;
                wave.format_tag = u16::from_le_bytes([bytes[body], bytes[body + 1]]);
                wave.channels = u16::from_le_bytes([bytes[body + 2], bytes[body + 3]]);
                if wave.channels == 0 {
                    return Err(Error::InvalidFormat);
                }
                wave.sample_rate = u32::from_le_bytes([
                    bytes[body + 4],
                    bytes[body + 5],
                    bytes[body + 6],
                    bytes[body + 7],
                ]);
                wave.bits_per_sample = u16::from_le_bytes([bytes[body + 14], bytes[body + 15]]);
            }
            b"data" => {
                let data_end = body.checked_add(size).ok_or(Error::Truncated)?;
                if data_end > bound {
                    return Err(Error::Truncated);
                }
                wave.data.extend_from_slice(&bytes[body..data_end]);
            }
            _ => {
                // A declared size that overflows or runs past the bound
                // (e.g. a truncated or corrupt trailing chunk) ends the
                // walk; the image parsed so far is kept.
                let Some(next) = body
                    .checked_add(size)
                    .and_then(|end| end.checked_add(size & 1))
                else {
                    break;
                };
                if next > bound {
                    break;
                }
                pos = next;
                continue;
            }
        }
        // An odd-sized chunk carries one pad byte; fmt/data payloads are
        // already verified inside the bound above.
        pos = body + size + (size & 1);
    }
    if !fmt_seen {
        return Err(Error::InvalidFormat);
    }
    Ok(wave)
}

/// True when the image is linear PCM (format tag 1); every other tag,
/// including `WAVE_FORMAT_EXTENSIBLE`, is treated as non-PCM.
pub fn is_pcm(wave: &Wave) -> bool {
    wave.format_tag == 1
}
