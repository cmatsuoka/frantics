//! `.TTM` — page-movie scene-object scripts: container chunks and the
//! `TT3` decoded record stream.

use alloc::vec::Vec;

use crate::chunk::{self, Chunk};
use crate::Error;

/// Record opcodes: two writer-alias words normalize on decode.
pub const ALIAS_TEXT_MARK: u16 = 0x1301;
pub const ALIAS_DRAW_MARK: u16 = 0x1311;
pub const ALIAS_TEXT_NORMAL: u16 = 0xC051;
pub const ALIAS_DRAW_NORMAL: u16 = 0xC061;

pub const VERSION: &[u8] = b"4.09\0";
pub const DEFAULT_PAGE_COUNT: u16 = 330;

const ARRAY_AF1F: u16 = 0xAF1F;
const ARRAY_AF2F: u16 = 0xAF2F;
const TERM_EXACT: u16 = 0x0FF0;

/// A sparse storyboard label from the `TTI:` sidecar.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TtiLabel {
    /// 1-based page number within 1..=page_count.
    pub page: u16,
    pub label: Vec<u8>,
}

/// One decoded TT3 record.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TtmRecord {
    /// `n0`/`n1`/`sk` record: normalized opcode plus its countable payload
    /// bytes (odd-tailed shapes such as the 5-byte `0x2012` form included).
    Words {
        opcode: u16,
        payload: Vec<u8>,
    },
    /// Counted pair table (`0xAF1F`/`0xAF2F`): `u32`-width pairs.
    Array {
        opcode: u16,
        entries: Vec<[u16; 2]>,
    },
    /// String record: text decoded from the NUL-terminated operand.
    String {
        opcode: u16,
        text: Vec<u8>,
    },
}

/// One page: the records between consecutive TERM markers.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TtmPage {
    pub records: Vec<TtmRecord>,
}

/// Parsed page movie.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Ttm {
    pub page_count: u16,
    pub pages: Vec<TtmPage>,
    /// Storyboard labels, empty when the record carries no `TTI:`.
    pub labels: Vec<TtiLabel>,
}

impl Ttm {
    /// Parse a `.TTM` payload and walk its decoded stream.
    pub fn parse(payload: &[u8]) -> Result<Self, Error> {
        let chunks = chunk::parse(payload)?;
        let ver = chunk::find(&chunks, b"VER:").ok_or(Error::InvalidFormat)?;
        if ver.container || ver.data != VERSION {
            return Err(Error::Unsupported);
        }
        let page_count = match chunk::find(&chunks, b"PAG:") {
            Some(pag) if !pag.container && pag.data.len() >= 2 => {
                u16::from_le_bytes([pag.data[0], pag.data[1]])
            }
            Some(_) => return Err(Error::InvalidFormat),
            None => DEFAULT_PAGE_COUNT,
        };
        let tt3 = chunk::find(&chunks, b"TT3:").ok_or(Error::InvalidFormat)?;
        if tt3.container {
            return Err(Error::InvalidFormat);
        }
        let stream = crate::stream::decode(&tt3.data)?;
        let mut walker = Walker::new(&stream, page_count as usize);
        let pages = walker.walk()?;
        let labels = match chunk::find(&chunks, b"TTI:") {
            Some(tti) => Self::parse_tti(tti, page_count)?,
            None => Vec::new(),
        };
        Ok(Self {
            page_count,
            pages,
            labels,
        })
    }

    /// `TTI:` body: a flagged chunk wrapping one `TAG:` leaf of
    /// `{ u16 count, count × { u16 page, NUL label } }`.
    fn parse_tti(tti: &Chunk, page_count: u16) -> Result<Vec<TtiLabel>, Error> {
        let owned;
        let data: &[u8] = if tti.container {
            owned = tti
                .children()?
                .into_iter()
                .find(|tag| &tag.tag == b"TAG:" && !tag.container)
                .map(|tag| tag.data)
                .ok_or(Error::InvalidFormat)?;
            owned.as_slice()
        } else {
            tti.data.as_slice()
        };
        if data.len() < 2 {
            return Err(Error::Truncated);
        }
        let count = u16::from_le_bytes([data[0], data[1]]) as usize;
        let mut labels = Vec::with_capacity(count);
        let mut pos = 2usize;
        for _ in 0..count {
            if pos + 2 > data.len() {
                return Err(Error::Truncated);
            }
            let page = u16::from_le_bytes([data[pos], data[pos + 1]]);
            if page == 0 || page > page_count {
                return Err(Error::InvalidFormat);
            }
            pos += 2;
            let nul = data[pos..]
                .iter()
                .position(|&b| b == 0)
                .map(|i| pos + i)
                .ok_or(Error::InvalidFormat)?;
            labels.push(TtiLabel {
                page,
                label: data[pos..nul].to_vec(),
            });
            pos = nul + 1;
        }
        if pos != data.len() {
            return Err(Error::InvalidFormat);
        }
        Ok(labels)
    }
}

fn normalize(opcode: u16) -> u16 {
    match opcode {
        ALIAS_TEXT_MARK => ALIAS_TEXT_NORMAL,
        ALIAS_DRAW_MARK => ALIAS_DRAW_NORMAL,
        op => op,
    }
}

struct Walker<'a> {
    t3: &'a [u8],
    pages: usize,
}

impl<'a> Walker<'a> {
    fn new(t3: &'a [u8], pages: usize) -> Self {
        Self { t3, pages }
    }

    fn word_at(&self, pos: usize) -> Option<u16> {
        let bytes = self.t3.get(pos..pos + 2)?;
        Some(u16::from_le_bytes([bytes[0], bytes[1]]))
    }

    fn walk(&mut self) -> Result<Vec<TtmPage>, Error> {
        let len = self.t3.len();
        let mut pos = 0usize;
        let mut pages = Vec::with_capacity(self.pages);
        let mut current: Vec<TtmRecord> = Vec::new();
        while pages.len() < self.pages {
            let opcode = self.word_at(pos).ok_or(Error::InvalidFormat)?;
            if opcode == TERM_EXACT {
                pages.push(TtmPage {
                    records: core::mem::take(&mut current),
                });
                pos += 2;
                continue;
            }
            if self.t3[pos] == 0xF0 && self.t3.get(pos + 2) == Some(&0x0F) {
                pages.push(TtmPage {
                    records: core::mem::take(&mut current),
                });
                pos += 3;
                continue;
            }
            let lo = opcode & 0xF;
            match lo {
                0 => {
                    current.push(TtmRecord::Words {
                        opcode: normalize(opcode),
                        payload: Vec::new(),
                    });
                    pos += 2;
                }
                1 => {
                    let end = pos + 4;
                    let bytes = self.t3.get(pos + 2..end).ok_or(Error::InvalidFormat)?;
                    current.push(TtmRecord::Words {
                        opcode: normalize(opcode),
                        payload: bytes.to_vec(),
                    });
                    pos = end;
                }
                2..=7 => {
                    let width = 2 + 2 * lo as usize;
                    let end = pos + width;
                    let bytes = self.t3.get(pos + 2..end).ok_or(Error::InvalidFormat)?;
                    current.push(TtmRecord::Words {
                        opcode: normalize(opcode),
                        payload: bytes.to_vec(),
                    });
                    pos = end;
                }
                0xF if opcode == ARRAY_AF1F || opcode == ARRAY_AF2F => {
                    let count = self.word_at(pos + 2).ok_or(Error::InvalidFormat)? as usize;
                    let end = pos + 4 + 4 * count;
                    let bytes = self.t3.get(pos + 4..end).ok_or(Error::InvalidFormat)?;
                    let mut entries = Vec::with_capacity(count);
                    let mut cursor = 0usize;
                    for _ in 0..count {
                        entries.push([
                            u16::from_le_bytes([bytes[cursor], bytes[cursor + 1]]),
                            u16::from_le_bytes([bytes[cursor + 2], bytes[cursor + 3]]),
                        ]);
                        cursor += 4;
                    }
                    current.push(TtmRecord::Array {
                        opcode: normalize(opcode),
                        entries,
                    });
                    pos = end;
                }
                0xF => {
                    let body = pos + 2;
                    let nul = self
                        .t3
                        .get(body..)
                        .and_then(|rest| rest.iter().position(|&b| b == 0))
                        .map(|i| body + i)
                        .ok_or(Error::InvalidFormat)?;
                    let text = self.t3[body..nul].to_vec();
                    let extra = usize::from(self.t3.get(nul + 1) == Some(&0));
                    current.push(TtmRecord::String {
                        opcode: normalize(opcode),
                        text,
                    });
                    pos = nul + 1 + extra;
                }
                _ => return Err(Error::InvalidFormat),
            }
            if pos > len {
                return Err(Error::InvalidFormat);
            }
        }
        if pos != len {
            return Err(Error::InvalidFormat);
        }
        Ok(pages)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec;
    use crate::chunk::leaf;

    #[test]
    fn deeply_nested_n1_fails_instead_of_overflowing() {
        let mut stream = Vec::new();
        for _ in 0..(64 * 1024) {
            stream.extend_from_slice(&[0x01, 0x00, 0x00, 0x00]);
        }
        let mut framed = alloc::vec![0u8; 5];
        framed[1..5].copy_from_slice(&(stream.len() as u32).to_le_bytes());
        framed.extend_from_slice(&stream);
        let payload = chunk::encode(&[
            leaf(*b"VER:", VERSION.to_vec()),
            leaf(*b"PAG:", vec![1, 0]),
            leaf(*b"TT3:", framed),
        ]);
        assert_eq!(Ttm::parse(&payload), Err(Error::InvalidFormat));
    }
}
