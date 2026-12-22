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
    /// An optional start-slot header (the label-id word) stays as the
    /// first item; skip it when the matching tag id differs from 1.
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
        // A missing final separator is walker-legal: the trailing
        // unterminated frame is dropped. Stored blobs always terminate.
        Ok((head, sequences))
    }
}

/// Item byte size (leading word included) by leading-word class.
fn item_size(word0: u16) -> usize {
    match word0 {
        0x2000 | 0x2005 => 10,
        0x2010 | 0x2015 | 0x2020 | 0x4000 | 0x4010 => 8,
        // The size-6 dispatch classes are exact keys; off-step words in the
        // ranges (e.g. 0x1015) fall through to the size-2 fallback.
        0x1010 | 0x1020 | 0x1030 | 0x1040 | 0x1050 | 0x1060 | 0x1070 => 6,
        0x1310 | 0x1320 | 0x1330 | 0x1340 | 0x1350 | 0x1360 | 0x1370 => 6,
        0xF010 | 0xF200 | 0xF210 | 0x1080 | 0x1380 | 0x1390 | 0x13A0 | 0x13A1 | 0x13B0
        | 0x13B1 | 0x13C0 | 0x13C1 | 0x3020 => 4,
        _ => 2,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn res_bytes(entries: &[(u16, &[u8])]) -> Vec<u8> {
        let mut out = (entries.len() as u16).to_le_bytes().to_vec();
        for &(key, name) in entries {
            out.extend_from_slice(&key.to_le_bytes());
            out.extend_from_slice(name);
            out.push(0);
        }
        out
    }

    fn encode_ads(res: &[u8], blob: &[u8], tags: &[u8]) -> Vec<u8> {
        let ver = chunk::leaf(*b"VER:", VERSION.to_vec());
        let scr = chunk::leaf(*b"SCR:", crate::lzw::encode_stream(blob));
        let ads = chunk::container(
            *b"ADS:",
            &[
                chunk::leaf(*b"RES:", res.to_vec()),
                scr,
                chunk::leaf(*b"TAG:", tags.to_vec()),
            ],
        );
        chunk::encode(&[ver, ads])
    }

    fn u16s(words: &[u16]) -> Vec<u8> {
        words.iter().flat_map(|w| w.to_le_bytes()).collect()
    }

    #[test]
    fn res_rejects_short_payload() {
        assert_eq!(Ads::parse_res(&[]), Err(Error::Truncated));
        assert_eq!(Ads::parse_res(&[0x01]), Err(Error::Truncated));
    }

    #[test]
    fn res_error_paths() {
        // Missing NUL terminator.
        let mut data = res_bytes(&[(7, b"MJTEST")]);
        data.pop();
        assert_eq!(Ads::parse_res(&data), Err(Error::InvalidFormat));
        // Trailing bytes after the last entry.
        let mut data = res_bytes(&[(7, b"MJTEST")]);
        data.push(0);
        assert_eq!(Ads::parse_res(&data), Err(Error::InvalidFormat));
        // Count larger than the entries present.
        assert_eq!(Ads::parse_res(&[0x02, 0x00]), Err(Error::Truncated));
        // Name longer than 20 bytes.
        let long = [b'x'; 21];
        let data = res_bytes(&[(7, &long)]);
        assert_eq!(Ads::parse_res(&data), Err(Error::InvalidFormat));
        // Valid round-trip.
        let data = res_bytes(&[(7, b"MJTEST"), (9, b"DOGS")]);
        assert_eq!(
            Ads::parse_res(&data).unwrap(),
            vec![(7, b"MJTEST".to_vec()), (9, b"DOGS".to_vec())]
        );
    }

    #[test]
    fn tags_error_paths() {
        assert_eq!(Ads::parse_tags(&[]), Err(Error::Truncated));
        // Missing NUL terminator.
        let mut data = res_bytes(&[(1, b"gag")]);
        data.pop();
        assert_eq!(Ads::parse_tags(&data), Err(Error::InvalidFormat));
        // Trailing bytes after the last entry.
        let mut data = res_bytes(&[(1, b"gag")]);
        data.push(0);
        assert_eq!(Ads::parse_tags(&data), Err(Error::InvalidFormat));
    }

    #[test]
    fn blob_error_paths() {
        // Odd length.
        assert_eq!(Ads::parse_blob(&[0x01, 0x00, 0xFF]), Err(Error::Truncated));
        // Wrong head word.
        assert_eq!(
            Ads::parse_blob(&u16s(&[2, 0xFFFF])),
            Err(Error::InvalidFormat)
        );
        // Item runs past the end of the blob.
        assert_eq!(Ads::parse_blob(&u16s(&[1, 0xF010])), Err(Error::Truncated));
        // More than MAX_SEQUENCES separators.
        let mut words = vec![1u16];
        words.extend(core::iter::repeat_n(SEPARATOR, MAX_SEQUENCES + 1));
        assert_eq!(Ads::parse_blob(&u16s(&words)), Err(Error::InvalidFormat));
    }

    #[test]
    fn blob_accepts_empty_frames_and_drops_unterminated_tail() {
        // Consecutive separators yield empty frames.
        let (head, seqs) = Ads::parse_blob(&u16s(&[1, SEPARATOR, SEPARATOR])).unwrap();
        assert_eq!(head, 1);
        assert_eq!(seqs, vec![Vec::new(), Vec::new()]);
        // A missing final separator drops the unterminated last frame.
        let (head, seqs) = Ads::parse_blob(&u16s(&[1, 0xF010, 0x01])).unwrap();
        assert_eq!(head, 1);
        assert!(seqs.is_empty());
    }

    #[test]
    fn item_size_uses_exact_dispatch_keys() {
        assert_eq!(item_size(0x2000), 10);
        assert_eq!(item_size(0x2005), 10);
        assert_eq!(item_size(0x2010), 8);
        assert_eq!(item_size(0x2015), 8);
        assert_eq!(item_size(0x4010), 8);
        assert_eq!(item_size(0xF010), 4);
        assert_eq!(item_size(0x3020), 4);
        for key in (0x1010..=0x1070).step_by(0x10) {
            assert_eq!(item_size(key), 6, "key {:#06x}", key);
        }
        for key in (0x1310..=0x1370).step_by(0x10) {
            assert_eq!(item_size(key), 6, "key {:#06x}", key);
        }
        // Off-step words inside the size-6 ranges are size-2 fallbacks.
        assert_eq!(item_size(0x1015), 2);
        assert_eq!(item_size(0x106F), 2);
        assert_eq!(item_size(0x1311), 2);
        assert_eq!(item_size(0x137F), 2);
        // Unknown and structural words fall back to size 2.
        assert_eq!(item_size(0xF000), 2);
        assert_eq!(item_size(0x0000), 2);
    }

    #[test]
    fn parse_round_trip() {
        let res = res_bytes(&[(7, b"MJTEST")]);
        let tags = res_bytes(&[(0xF010, b"gag")]);
        let blob = u16s(&[1, 0xF010, 0x0001, SEPARATOR]);
        let ads = Ads::parse(&encode_ads(&res, &blob, &tags)).unwrap();
        assert_eq!(ads.head, 1);
        assert_eq!(ads.res, vec![(7, b"MJTEST".to_vec())]);
        assert_eq!(ads.tags, vec![(0xF010, b"gag".to_vec())]);
        assert_eq!(
            ads.sequences,
            vec![vec![AdsItem {
                word0: 0xF010,
                payload: vec![0x0001],
            }]]
        );
    }
}
