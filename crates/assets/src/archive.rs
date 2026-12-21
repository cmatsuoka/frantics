//! `RESOURCE.MAP` + `RESOURCE.001` archive parsing and canonical repacking.
//!
//! Records are stored back-to-back in map-entry order; the MAP index holds
//! each record's name checksum id and absolute data-file offset.

use alloc::string::String;
use alloc::vec::Vec;

use crate::Error;

/// Mandatory MAP header bytes. They also permute the name bytes used by
/// [`checksum`], so they must never be changed.
pub const MAP_HEADER: [u8; 4] = [0x00, 0x01, 0x05, 0x07];
const MAP_FIXED_LEN: usize = 21;
const RECORD_HEADER_LEN: usize = 17;
const NAME_FIELD_LEN: usize = 13;

/// One archive record. `name_field` preserves the raw fixed-width field
/// (including stale pad bytes after NUL) for byte-identical repacks.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Record {
    /// Checksum-derived record id, also the MAP lookup key.
    pub id: u32,
    /// Name decoded from the field up to the first NUL.
    pub name: String,
    pub name_field: [u8; NAME_FIELD_LEN],
    pub payload: Vec<u8>,
}

impl Record {
    /// Create a new record with an uppercase name, zero pad, and checksum id.
    pub fn new(name: &str, payload: Vec<u8>) -> Result<Self, Error> {
        let name = name.to_ascii_uppercase();
        let bytes = name.as_bytes();
        if bytes.len() > 12 || bytes.is_empty() {
            return Err(Error::InvalidName);
        }
        let mut name_field = [0u8; NAME_FIELD_LEN];
        name_field[..bytes.len()].copy_from_slice(bytes);
        let id = checksum(&name);
        Ok(Self {
            id,
            name,
            name_field,
            payload,
        })
    }

    /// Rebuild a record from its raw name field, preserving pad bytes.
    pub fn from_fields(name_field: [u8; NAME_FIELD_LEN], id: u32, payload: Vec<u8>) -> Result<Self, Error> {
        let nul = name_field
            .iter()
            .position(|&b| b == 0)
            .ok_or(Error::InvalidName)?;
        let name = core::str::from_utf8(&name_field[..nul])
            .map_err(|_| Error::InvalidName)?
            .into();
        Ok(Self {
            id,
            name,
            name_field,
            payload,
        })
    }
}

/// Fold ASCII lowercase to uppercase for checksum computation.
fn fold_byte(byte: u8) -> u8 {
    if byte.is_ascii_lowercase() {
        byte - 0x20
    } else {
        byte
    }
}

/// Record-id checksum over the basename (after the last `:` or `\`).
///
/// Algorithm: fold case, sum and XOR the bytes, permute the first 13 name bytes through `MAP_HEADER`,
/// then combine the 16-bit sum×XOR product with the permuted value including
/// its high/low carry adjustment.
pub fn checksum(name: &str) -> u32 {
    let bytes = name.as_bytes();
    let mut base = bytes;
    let mut sep: Option<usize> = None;
    for (i, &b) in bytes.iter().enumerate() {
        if b == b':' || b == b'\\' {
            sep = Some(i);
        }
    }
    if let Some(index) = sep {
        base = &bytes[index + 1..];
    }
    let mut folded = [0u8; NAME_FIELD_LEN];
    let len = base.len().min(NAME_FIELD_LEN);
    let mut s: u16 = 0;
    let mut x: u8 = 0;
    for i in 0..len {
        let b = fold_byte(base[i]);
        folded[i] = b;
        s = s.wrapping_add(b as u16);
        x ^= b;
    }
    let mut v: u32 = 0;
    for &h in &MAP_HEADER {
        v = v.wrapping_shl(8).wrapping_add(folded[h as usize] as u32);
    }
    let prod16 = (s as u32 * x as u32) & 0xFFFF;
    let dx = if prod16 & 0x8000 != 0 { 0xFFFF } else { 0 };
    let lo = (v & 0xFFFF) + prod16;
    let hi = (v >> 16) + dx + if lo > 0xFFFF { 1 } else { 0 };
    ((hi & 0xFFFF) << 16) | (lo & 0xFFFF)
}

/// Parsed archive index plus all records in MAP order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Archive {
    pub group_name: [u8; NAME_FIELD_LEN],
    pub records: Vec<Record>,
}

impl Archive {
    /// Parse and validate the MAP/data pair: header, size arithmetic,
    /// contiguous spans, name fields, unique nonzero ids, and id checksums.
    pub fn parse(map: &[u8], data: &[u8]) -> Result<Self, Error> {
        if map.len() < MAP_FIXED_LEN {
            return Err(Error::Truncated);
        }
        if map[..4] != MAP_HEADER {
            return Err(Error::InvalidMagic);
        }
        if u16::from_le_bytes([map[4], map[5]]) != 1 {
            return Err(Error::InvalidFormat);
        }
        let mut group_name = [0u8; NAME_FIELD_LEN];
        group_name.copy_from_slice(&map[6..19]);
        let count = u16::from_le_bytes([map[19], map[20]]) as usize;
        if map.len() != MAP_FIXED_LEN + 8 * count {
            return Err(Error::InvalidFormat);
        }
        if count == 0 {
            if !data.is_empty() {
                return Err(Error::InvalidFormat);
            }
            return Ok(Self {
                group_name,
                records: Vec::new(),
            });
        }
        let mut entries = Vec::with_capacity(count);
        for i in 0..count {
            let base = MAP_FIXED_LEN + 8 * i;
            let id = u32::from_le_bytes([map[base], map[base + 1], map[base + 2], map[base + 3]]);
            let offset =
                u32::from_le_bytes([map[base + 4], map[base + 5], map[base + 6], map[base + 7]])
                    as usize;
            entries.push((id, offset));
        }
        if entries[0].1 != 0 {
            return Err(Error::InvalidFormat);
        }
        // The end-of-table sentinel is 0, so zero ids are never valid.
        let mut seen = Vec::with_capacity(count);
        for &(id, _) in &entries {
            if id == 0 || seen.contains(&id) {
                return Err(Error::DuplicateId);
            }
            seen.push(id);
        }
        let mut records = Vec::with_capacity(count);
        for i in 0..count {
            let (id, offset) = entries[i];
            // A record spans up to the next record's offset (or EOF); the
            // payload-size check below also enforces contiguity.
            let end = if i + 1 < count {
                entries[i + 1].1
            } else {
                data.len()
            };
            if end <= offset || offset.checked_add(RECORD_HEADER_LEN).map_or(true, |h| h > end) {
                return Err(Error::Truncated);
            }
            if i + 1 < count && entries[i + 1].1 <= offset {
                return Err(Error::InvalidFormat);
            }
            let mut name_field = [0u8; NAME_FIELD_LEN];
            name_field.copy_from_slice(&data[offset..offset + NAME_FIELD_LEN]);
            let size = u32::from_le_bytes([
                data[offset + 13],
                data[offset + 14],
                data[offset + 15],
                data[offset + 16],
            ]) as usize;
            let payload_start = offset + RECORD_HEADER_LEN;
            let payload_end = payload_start.checked_add(size).ok_or(Error::Truncated)?;
            if payload_end != end {
                return Err(Error::Truncated);
            }
            let record = Record::from_fields(name_field, id, data[payload_start..payload_end].to_vec())?;
            if checksum(&record.name) != id {
                return Err(Error::ChecksumMismatch);
            }
            records.push(record);
        }
        Ok(Self { group_name, records })
    }

    /// Canonically repack records back-to-back and regenerate the MAP.
    ///
    /// Returns `(map, data)`; unmodified archives reproduce the shipped
    /// bytes exactly because raw name fields and ids are preserved.
    pub fn encode(&self) -> Result<(Vec<u8>, Vec<u8>), Error> {
        let count = self.records.len();
        if count > u16::MAX as usize {
            return Err(Error::InvalidFormat);
        }
        let mut offsets = Vec::with_capacity(count);
        let mut data_len: usize = 0;
        for record in &self.records {
            offsets.push(data_len as u32);
            data_len = data_len
                .checked_add(RECORD_HEADER_LEN + record.payload.len())
                .ok_or(Error::OutOfRange)?;
            if record.payload.len() > 0x7FFF_FFFF {
                return Err(Error::OutOfRange);
            }
        }
        let mut data = Vec::with_capacity(data_len);
        for record in &self.records {
            data.extend_from_slice(&record.name_field);
            data.extend_from_slice(&(record.payload.len() as u32).to_le_bytes());
            data.extend_from_slice(&record.payload);
        }
        // MAP header + one group entry: 13-byte data-file name field,
        // record count, then id/offset pairs in record order.
        let mut map = Vec::with_capacity(MAP_FIXED_LEN + 8 * count);
        map.extend_from_slice(&MAP_HEADER);
        map.extend_from_slice(&1u16.to_le_bytes());
        map.extend_from_slice(&self.group_name);
        map.extend_from_slice(&(count as u16).to_le_bytes());
        for (record, offset) in self.records.iter().zip(offsets) {
            map.extend_from_slice(&record.id.to_le_bytes());
            map.extend_from_slice(&offset.to_le_bytes());
        }
        Ok((map, data))
    }

    /// Case-insensitive exact-name lookup (archive names are unique).
    pub fn get(&self, name: &str) -> Option<&Record> {
        self.records
            .iter()
            .find(|record| record.name.eq_ignore_ascii_case(name))
    }

    /// Fetch a record by its MAP order (== data-file order).
    pub fn get_index(&self, index: usize) -> Option<&Record> {
        self.records.get(index)
    }

    /// Fetch a record by its checksum id (the runtime probe's first step).
    pub fn get_by_id(&self, id: u32) -> Option<&Record> {
        self.records.iter().find(|record| record.id == id)
    }
}
