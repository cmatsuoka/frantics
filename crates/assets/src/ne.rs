//! Embedded resources of the program image: resource directory, name
//! table, and WAVE sound-effect extraction.
//!
//! Directory type words are treated as opaque; a block's type is
//! identified through the zero-terminated type name its entries carry in
//! the resource name-table block, so no type-word constant is hardcoded.

use alloc::vec::Vec;

use crate::wave::{self, Wave};
use crate::Error;

pub const WAVE_TYPE_NAME: &[u8] = b"WAVE";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NameEntry {
    /// Directory type word this entry names.
    pub type_word: u16,
    pub ordinal: u8,
    /// Type name without the NUL (e.g. `WAVE`).
    pub type_name: Vec<u8>,
    /// Resource name without the NUL.
    pub name: Vec<u8>,
}

/// One extracted embedded WAVE resource.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EmbeddedWave {
    pub ordinal: u16,
    pub name: Vec<u8>,
    pub wave: Wave,
}

/// Parsed embedded-resource inventory.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct NeResources {
    pub module_name: Vec<u8>,
    pub names: Vec<NameEntry>,
    pub waves: Vec<EmbeddedWave>,
}

struct Block {
    type_word: u16,
    records: Vec<Record>,
}

struct Record {
    file_offset: usize,
    byte_size: usize,
    ordinal: u16,
}

impl Block {
    fn record(&self, ordinal: u16) -> Option<&Record> {
        self.records.iter().find(|record| record.ordinal == ordinal)
    }
}

/// Parse the executable image and extract all named WAVE resources.
pub fn parse(image: &[u8]) -> Result<NeResources, Error> {
    if image.len() < 0x40 {
        return Err(Error::Truncated);
    }
    let ne = u32::from_le_bytes([image[0x3C], image[0x3D], image[0x3E], image[0x3F]]) as usize;
    let magic_end = ne.checked_add(2).ok_or(Error::Truncated)?;
    if image.get(ne..magic_end).ok_or(Error::Truncated)? != b"NE" {
        return Err(Error::InvalidMagic);
    }
    let field = |offset: usize| -> Result<usize, Error> {
        let at = ne
            .checked_add(offset)
            .filter(|&at| at <= image.len() - 2)
            .ok_or(Error::Truncated)?;
        Ok(u16::from_le_bytes([image[at], image[at + 1]]) as usize)
    };
    let resource_table = field(0x24)?;
    let resident_name = field(0x26)?;
    let module_reference = field(0x28)?;
    let align = field(0x32)?;
    if align >= 32 {
        return Err(Error::InvalidFormat);
    }

    // Resource table: alignment word first, then type blocks until the
    // zero type-word terminator (bounded by the module reference table).
    let at = ne
        .checked_add(resource_table)
        .filter(|&at| at <= image.len() - 2)
        .ok_or(Error::Truncated)?;
    if u16::from_le_bytes([image[at], image[at + 1]]) as usize != align {
        return Err(Error::InvalidFormat);
    }
    let table_end = ne
        .checked_add(module_reference)
        .ok_or(Error::Truncated)?
        .min(image.len());
    let mut pos = at + 2;
    let mut blocks = Vec::new();
    while pos + 8 <= table_end {
        let type_word = u16::from_le_bytes([image[pos], image[pos + 1]]);
        if type_word == 0 {
            break;
        }
        let count = u16::from_le_bytes([image[pos + 2], image[pos + 3]]) as usize;
        pos += 8;
        let mut records = Vec::with_capacity(count);
        for _ in 0..count {
            if pos + 12 > table_end {
                return Err(Error::Truncated);
            }
            let offset_units = u16::from_le_bytes([image[pos], image[pos + 1]]) as usize;
            let size_units = u16::from_le_bytes([image[pos + 2], image[pos + 3]]) as usize;
            let id = u16::from_le_bytes([image[pos + 6], image[pos + 7]]);
            if id & 0x8000 == 0 {
                return Err(Error::InvalidFormat);
            }
            records.push(Record {
                file_offset: offset_units
                    .checked_shl(align as u32)
                    .ok_or(Error::InvalidFormat)?,
                byte_size: size_units
                    .checked_shl(align as u32)
                    .ok_or(Error::InvalidFormat)?,
                ordinal: id & 0x7FFF,
            });
            pos += 12;
        }
        blocks.push(Block { type_word, records });
    }

    // Resident name table: the first entry is {length byte, module name}.
    let at = ne
        .checked_add(resident_name)
        .filter(|&at| at < image.len())
        .ok_or(Error::Truncated)?;
    let module_len = image[at] as usize;
    let name_start = at.checked_add(1).ok_or(Error::Truncated)?;
    let name_end = name_start.checked_add(module_len).ok_or(Error::Truncated)?;
    let module_name = image
        .get(name_start..name_end)
        .ok_or(Error::Truncated)?
        .to_vec();

    // Locate the name table: the first block whose ordinal-1 slot parses
    // as a valid entry chain. Assumption: only the name-table block yields
    // a parseable chain; a crafted image could shadow it with an earlier
    // block whose slot happens to parse.
    let names: Vec<NameEntry> = blocks
        .iter()
        .filter_map(|block| {
            let record = block.record(1)?;
            parse_name_table(slot_slice(image, record).ok()?).ok()
        })
        .next()
        .ok_or(Error::InvalidFormat)?;

    // Resolve each block's type through the name table, then extract the
    // WAVE resources. Slots are alignment-padded: trim to the RIFF image.
    let mut resources = NeResources {
        module_name,
        names,
        waves: Vec::new(),
    };
    for block in &blocks {
        // Blocks without name-table entries (the name table itself, integer
        // ordinal types) carry no named resources to extract.
        let Some(entry) = resources
            .names
            .iter()
            .find(|entry| entry.type_word == block.type_word)
        else {
            continue;
        };
        if entry.type_name != WAVE_TYPE_NAME {
            continue;
        }
        for record in &block.records {
            let element = resources
                .names
                .iter()
                .find(|entry| {
                    entry.type_word == block.type_word && entry.ordinal as u16 == record.ordinal
                })
                .ok_or(Error::InvalidFormat)?;
            let slot = slot_slice(image, record)?;
            let wave = wave::parse(trimmed_riff(slot)?)?;
            resources.waves.push(EmbeddedWave {
                ordinal: record.ordinal,
                name: element.name.clone(),
                wave,
            });
        }
    }
    Ok(resources)
}

/// Name-table entry chain: `[u16 total_len][u16 type][u8 ordinal]
/// [u8 0x80][typename NUL][name NUL]`, entry spans packed back to back;
/// the slot may be zero-padded past the last entry.
fn parse_name_table(slot: &[u8]) -> Result<Vec<NameEntry>, Error> {
    let mut entries = Vec::new();
    let mut pos = 0usize;
    while pos + 8 <= slot.len() {
        let total_len = u16::from_le_bytes([slot[pos], slot[pos + 1]]) as usize;
        if total_len == 0 {
            break;
        }
        if total_len < 8
            || pos
                .checked_add(total_len)
                .map(|end| end > slot.len())
                .unwrap_or(true)
        {
            return Err(Error::InvalidFormat);
        }
        let type_word = u16::from_le_bytes([slot[pos + 2], slot[pos + 3]]);
        let ordinal = slot[pos + 4];
        if slot[pos + 5] != 0x80 {
            return Err(Error::InvalidFormat);
        }
        let mut cursor = pos + 6;
        let type_end = scan_nul(slot, cursor, pos + total_len)?;
        let type_name = slot[cursor..type_end].to_vec();
        cursor = type_end + 1;
        let name_end = scan_nul(slot, cursor, pos + total_len)?;
        let name = slot[cursor..name_end].to_vec();
        entries.push(NameEntry {
            type_word,
            ordinal,
            type_name,
            name,
        });
        pos += total_len;
    }
    if entries.is_empty() {
        return Err(Error::InvalidFormat);
    }
    Ok(entries)
}

fn scan_nul(slot: &[u8], start: usize, bound: usize) -> Result<usize, Error> {
    for cursor in start..bound.min(slot.len()) {
        if slot[cursor] == 0 {
            return Ok(cursor);
        }
    }
    Err(Error::InvalidFormat)
}

fn slot_slice<'a>(image: &'a [u8], record: &Record) -> Result<&'a [u8], Error> {
    let end = record
        .file_offset
        .checked_add(record.byte_size)
        .ok_or(Error::Truncated)?;
    image
        .get(record.file_offset..end)
        .filter(|slot| !slot.is_empty())
        .ok_or(Error::Truncated)
}

/// Trim a padded directory slot to the actual RIFF image (`8 + riff_size`).
/// The declared size must fit the slot; a RIFF overrunning its directory
/// entry is rejected rather than clamped.
fn trimmed_riff(slot: &[u8]) -> Result<&[u8], Error> {
    if slot.len() < 12 || &slot[0..4] != b"RIFF" || &slot[8..12] != b"WAVE" {
        return Err(Error::InvalidMagic);
    }
    let riff_size = u32::from_le_bytes([slot[4], slot[5], slot[6], slot[7]]) as usize;
    let end = riff_size
        .checked_add(8)
        .filter(|&end| end <= slot.len())
        .ok_or(Error::InvalidFormat)?;
    Ok(&slot[..end])
}

#[cfg(test)]
mod tests {
    use super::*;

    const NE_BASE: usize = 0x40;
    const RT: usize = NE_BASE + 0x40;
    const RN: usize = RT + 48;
    const WS: usize = RN + 16;
    const RIFF_LEN: usize = 48;
    const NT: usize = WS + RIFF_LEN;

    fn put_u16(image: &mut [u8], at: usize, value: u16) {
        image[at..at + 2].copy_from_slice(&value.to_le_bytes());
    }

    fn synthetic_ne() -> Vec<u8> {
        let samples = [0x11u8, 0x22, 0x33, 0x44];
        let mut fmt = b"fmt ".to_vec();
        fmt.extend_from_slice(&16u32.to_le_bytes());
        fmt.extend_from_slice(&1u16.to_le_bytes());
        fmt.extend_from_slice(&1u16.to_le_bytes());
        fmt.extend_from_slice(&11025u32.to_le_bytes());
        fmt.extend_from_slice(&11025u32.to_le_bytes());
        fmt.extend_from_slice(&1u16.to_le_bytes());
        fmt.extend_from_slice(&8u16.to_le_bytes());
        let mut riff = b"RIFF".to_vec();
        let body_len = 4 + fmt.len() + 8 + samples.len();
        riff.extend_from_slice(&(body_len as u32).to_le_bytes());
        riff.extend_from_slice(b"WAVE");
        riff.extend_from_slice(&fmt);
        riff.extend_from_slice(b"data");
        riff.extend_from_slice(&(samples.len() as u32).to_le_bytes());
        riff.extend_from_slice(&samples);
        assert_eq!(riff.len(), RIFF_LEN);

        let mut image = vec![0u8; NT + 32];
        image[0x3C..NE_BASE].copy_from_slice(&(NE_BASE as u32).to_le_bytes());
        image[NE_BASE] = b'N';
        image[NE_BASE + 1] = b'E';
        put_u16(&mut image, NE_BASE + 0x24, (RT - NE_BASE) as u16);
        put_u16(&mut image, NE_BASE + 0x26, (RN - NE_BASE) as u16);
        put_u16(&mut image, NE_BASE + 0x28, ((RT - NE_BASE) + 44) as u16);
        put_u16(&mut image, RT + 2, 0xF005);
        put_u16(&mut image, RT + 4, 1);
        put_u16(&mut image, RT + 10, WS as u16);
        put_u16(&mut image, RT + 12, RIFF_LEN as u16);
        put_u16(&mut image, RT + 16, 0x8001);
        put_u16(&mut image, RT + 22, 0x0003);
        put_u16(&mut image, RT + 24, 1);
        put_u16(&mut image, RT + 30, NT as u16);
        put_u16(&mut image, RT + 32, 32);
        put_u16(&mut image, RT + 36, 0x8001);
        image[RN] = 8;
        image[RN + 1..RN + 9].copy_from_slice(b"SCRNATIC");
        image[WS..WS + riff.len()].copy_from_slice(&riff);
        put_u16(&mut image, NT, 20);
        put_u16(&mut image, NT + 2, 0xF005);
        image[NT + 4] = 1;
        image[NT + 5] = 0x80;
        image[NT + 6..NT + 11].copy_from_slice(b"WAVE\0");
        image[NT + 11..NT + 20].copy_from_slice(b"WAVESFX1\0");
        image
    }

    #[test]
    fn synthetic_image_extracts_one_wave() {
        let resources = parse(&synthetic_ne()).unwrap();
        assert_eq!(resources.module_name, b"SCRNATIC".to_vec());
        assert_eq!(resources.names.len(), 1);
        assert_eq!(resources.waves.len(), 1);
        let wave = &resources.waves[0];
        assert_eq!(wave.ordinal, 1);
        assert_eq!(wave.name, b"WAVESFX1".to_vec());
        assert!(wave::is_pcm(&wave.wave));
        assert_eq!(wave.wave.data, vec![0x11, 0x22, 0x33, 0x44]);
    }

    #[test]
    fn bad_magic_is_rejected() {
        let mut image = synthetic_ne();
        image[NE_BASE] = b'X';
        assert_eq!(parse(&image), Err(Error::InvalidMagic));
    }

    #[test]
    fn truncated_image_fails_without_panicking() {
        // The module reference table bound used to run past the image end,
        // so the block walk indexed out-of-bounds bytes.
        let mut image = synthetic_ne();
        image.truncate(RT + 30);
        assert_eq!(parse(&image), Err(Error::Truncated));
        let image = synthetic_ne();
        assert!(parse(&image[..NT - 4]).is_err());
    }

    #[test]
    fn oversized_align_is_rejected() {
        let mut image = synthetic_ne();
        put_u16(&mut image, NE_BASE + 0x32, 100);
        put_u16(&mut image, RT, 100);
        assert_eq!(parse(&image), Err(Error::InvalidFormat));
    }

    #[test]
    fn align_word_mismatch_is_rejected() {
        let mut image = synthetic_ne();
        put_u16(&mut image, RT, 9);
        assert_eq!(parse(&image), Err(Error::InvalidFormat));
    }

    #[test]
    fn riff_size_overrunning_the_slot_is_rejected() {
        let mut image = synthetic_ne();
        image[WS + 4..WS + 8].copy_from_slice(&0xFFFFu32.to_le_bytes());
        assert_eq!(parse(&image), Err(Error::InvalidFormat));
    }
}
