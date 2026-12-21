//! `.ADS` — packaged gag animation records.
//!
//! Container: `VER:` ("1.09"), then a flagged `ADS:` holding the `RES:`
//! scene-object manifest, the LZW-compressed `SCR:` blob, and the `TAG:`
//! author label list. The decoded blob walks by a fixed item size-class
//! table into 0xFFFF-delimited sequences; the size walk is complete for
//! stored data (no bytecode execution here).

use alloc::vec::Vec;

use crate::chunk;
use crate::Error;

pub const VERSION: &[u8] = b"1.09\0";
pub const SEPARATOR: u16 = 0xFFFF;
pub const MAX_SEQUENCES: usize = 80;

/// One blob item: the leading word (dispatch key/size class) plus its
/// fixed-width payload words.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AdsItem {
    pub word0: u16,
    pub payload: Vec<u16>,
}

/// Parsed gag record body.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Ads {
    /// Scene-object manifest entries `(key, name)` in stored order.
    pub res: Vec<(u16, Vec<u8>)>,
    /// Blob head word (always 1 in stored data).
    pub head: u16,
    /// Sequences in blob order, each a run of items between separators.
    pub sequences: Vec<Vec<AdsItem>>,
    /// `(label_id, label)` in list order; order equals sequence order.
    pub tags: Vec<(u16, Vec<u8>)>,
}

impl Ads {
    /// Parse a `.ADS` payload: container, manifest, and decoded blob walk.
    ///
    /// The structural walk consumes the decoded blob exactly; a truncated
    /// item or a malformed list aborts with an error.
    pub fn parse(payload: &[u8]) -> Result<Self, Error> {
        let chunks = chunk::parse(payload)?;
        let ver = chunk::find(&chunks, b"VER:").ok_or(Error::InvalidFormat)?;
        if ver.container || ver.data != VERSION {
            return Err(Error::Unsupported);
        }
        let ads = chunk::find(&chunks, b"ADS:").ok_or(Error::InvalidFormat)?;
        if !ads.container {
            return Err(Error::InvalidFormat);
        }
        let children = ads.children()?;
        if children.len() != 3 {
            return Err(Error::InvalidFormat);
        }
        let (res, blob, tags) = (&children[0], &children[1], &children[2]);
        if res.container || blob.container || tags.container {
            return Err(Error::InvalidFormat);
        }
        if &res.tag != b"RES:" || &blob.tag != b"SCR:" || &tags.tag != b"TAG:" {
            return Err(Error::InvalidFormat);
        }
        let (res, tags) = (Self::parse_res(&res.data)?, Self::parse_tags(&tags.data)?);
        let decoded = crate::lzw::decode_stream(&blob.data)?;
        let (head, sequences) = Self::parse_blob(&decoded)?;
        if tags.len() != sequences.len() {
            return Err(Error::InvalidFormat);
        }
        Ok(Self {
            res,
            head,
            sequences,
            tags,
        })
    }

    fn parse_res(data: &[u8]) -> Result<Vec<(u16, Vec<u8>)>, Error> {
        let count = u16::from_le_bytes([data[0], data[1]]) as usize;
        let mut entries = Vec::with_capacity(count);
        let mut pos = 2usize;
        for _ in 0..count {
            if pos + 2 > data.len() {
                return Err(Error::Truncated);
            }
            let key = u16::from_le_bytes([data[pos], data[pos + 1]]);
            pos += 2;
            let nul = data[pos..].iter().position(|&b| b == 0).map(|i| pos + i).ok_or(Error::InvalidFormat)?;
            let name = data[pos..nul].to_vec();
            if name.len() > 20 {
                return Err(Error::InvalidFormat);
            }
            entries.push((key, name));
            pos = nul + 1;
        }
        if pos != data.len() {
            return Err(Error::InvalidFormat);
        }
        Ok(entries)
    }

    fn parse_tags(data: &[u8]) -> Result<Vec<(u16, Vec<u8>)>, Error> {
        if data.len() < 2 {
            return Err(Error::Truncated);
        }
        let count = u16::from_le_bytes([data[0], data[1]]) as usize;
        let mut entries = Vec::with_capacity(count);
        let mut pos = 2usize;
        for _ in 0..count {
            if pos + 2 > data.len() {
                return Err(Error::Truncated);
            }
            let id = u16::from_le_bytes([data[pos], data[pos + 1]]);
            pos += 2;
            let nul = data[pos..].iter().position(|&b| b == 0).map(|i| pos + i).ok_or(Error::InvalidFormat)?;
            entries.push((id, data[pos..nul].to_vec()));
            pos = nul + 1;
        }
        if pos != data.len() {
            return Err(Error::InvalidFormat);
        }
        Ok(entries)
    }

    fn parse_blob(blob: &[u8]) -> Result<(u16, Vec<Vec<AdsItem>>), Error> {
        if blob.len() < 2 || blob.len() % 2 != 0 {
            return Err(Error::Truncated);
        }
        let head = u16::from_le_bytes([blob[0], blob[1]]);
        if head != 1 {
            return Err(Error::InvalidFormat);
        }
        let mut sequences = Vec::new();
        let mut current: Vec<AdsItem> = Vec::new();
        let (mut pos, mut count) = (2usize, 0usize);
        while pos < blob.len() {
            let word0 = u16::from_le_bytes([blob[pos], blob[pos + 1]]);
            if word0 == SEPARATOR {
                count += 1;
                if count > MAX_SEQUENCES {
                    return Err(Error::InvalidFormat);
                }
                sequences.push(core::mem::take(&mut current));
                pos += 2;
                continue;
            }
            let size = item_size(word0);
            if pos + size > blob.len() {
                return Err(Error::Truncated);
            }
            let mut payload = Vec::with_capacity(size / 2 - 1);
            let mut cursor = pos + 2;
            while cursor < pos + size {
                payload.push(u16::from_le_bytes([blob[cursor], blob[cursor + 1]]));
                cursor += 2;
            }
            current.push(AdsItem { word0, payload });
            pos += size;
        }
        if !current.is_empty() {
            // Data always ends on a separator; a non-empty tail walks as an
            // unterminated frame, which stored blobs never contain.
            return Err(Error::InvalidFormat);
        }
        Ok((head, sequences))
    }
}

/// Item byte size (leading word included) by leading-word class.
fn item_size(word0: u16) -> usize {
    match word0 {
        0x2000 | 0x2005 => 10,
        0x2010 | 0x2015 | 0x2020 | 0x4000 | 0x4010 => 8,
        0x1010..=0x1070 | 0x1310..=0x1370 => 6,
        0xF010 | 0xF200 | 0xF210 | 0x1080 | 0x1380 | 0x1390 | 0x13A0 | 0x13A1 | 0x13B0
        | 0x13B1 | 0x13C0 | 0x13C1 | 0x3020 => 4,
        _ => 2,
    }
}
