//! Incremental DEFLATE (RFC 1951) decompressor: consumes compressed bytes
//! from a [`Reader`] and produces output plus a running CRC-32, resumable at
//! any byte boundary so the ZIP layer can feed arbitrary chunks.

use alloc_lib::vec::Vec;

use crate::crc32;
use crate::error::Error;
use crate::reader::Reader;

const MAX_LITLEN_CODES: usize = 288;
const MAX_DIST_CODES: usize = 32;
const MAX_CODES: usize = 320;
const MAX_BITS: usize = 15;

/// Canonical Huffman decoding table in the classic count/symbol form:
/// `count[len]` codes per length, symbols packed by length.
pub struct Huffman {
    count: [u16; MAX_BITS + 1],
    symbol: [u16; MAX_CODES],
}

impl Huffman {
    fn empty() -> Self {
        Self {
            count: [0; MAX_BITS + 1],
            symbol: [0; MAX_CODES],
        }
    }

    /// Builds the table from code lengths, rejecting over-subscribed sets
    /// (checked via the Kraft inequality). Incomplete sets are allowed here
    /// and surface as a format error while decoding.
    fn build(lengths: &[u8]) -> Result<Self, Error> {
        if lengths.len() > MAX_CODES {
            return Err(Error::Format);
        }
        let mut huffman = Self::empty();
        for &len in lengths {
            if len as usize > MAX_BITS {
                return Err(Error::Format);
            }
            huffman.count[len as usize] += 1;
        }
        huffman.count[0] = 0;

        let mut left: i32 = 1;
        for len in 1..=MAX_BITS {
            left <<= 1;
            left -= huffman.count[len] as i32;
            if left < 0 {
                return Err(Error::Format);
            }
        }

        let mut offsets = [0usize; MAX_BITS + 1];
        for len in 1..MAX_BITS {
            offsets[len + 1] = offsets[len] + huffman.count[len] as usize;
        }
        for (symbol, &len) in lengths.iter().enumerate() {
            if len != 0 {
                let offset = &mut offsets[len as usize];
                huffman.symbol[*offset] = symbol as u16;
                *offset += 1;
            }
        }
        Ok(huffman)
    }
}

/// LSB-first bit cursor over a [`Reader`]; holds at most 64 buffered bits.
pub struct BitReader {
    bits: u64,
    /// Buffered bit count.
    len: u8,
}

impl BitReader {
    fn new() -> Self {
        Self { bits: 0, len: 0 }
    }

    fn fill_to(&mut self, reader: &mut Reader, n: u8) {
        while self.len < n {
            let Some(byte) = reader.pull_byte() else {
                break;
            };
            self.bits |= (byte as u64) << self.len;
            self.len += 8;
        }
    }

    /// Reads `n` low-order bits, or `None` if fewer remain buffered.
    pub fn read(&mut self, reader: &mut Reader, n: u8) -> Option<u32> {
        if n == 0 {
            return Some(0);
        }
        self.fill_to(reader, n);
        if self.len < n {
            return None;
        }
        let mask = if n >= 32 {
            0xffff_ffffu64
        } else {
            (1u64 << n) - 1
        };
        let value = (self.bits & mask) as u32;
        self.bits >>= n;
        self.len -= n;
        Some(value)
    }

    /// Walks the canonical code one bit at a time; `Ok(None)` means the
    /// symbol straddles the buffered input.
    fn decode(&mut self, reader: &mut Reader, huffman: &Huffman) -> Result<Option<u16>, Error> {
        self.fill_to(reader, MAX_BITS as u8);
        let available = self.len as usize;
        let mut code: i32 = 0;
        let mut first: i32 = 0;
        let mut index: usize = 0;
        for len in 1..=MAX_BITS {
            if len > available {
                return Ok(None);
            }
            let bit = ((self.bits >> (len - 1)) & 1) as i32;
            code = (code << 1) | bit;
            let count = huffman.count[len] as i32;
            if code - count < first {
                if code < first {
                    return Err(Error::Format);
                }
                let symbol_index = index + (code - first) as usize;
                if symbol_index >= huffman.symbol.len() {
                    return Err(Error::Format);
                }
                let symbol = huffman.symbol[symbol_index];
                self.bits >>= len;
                self.len -= len as u8;
                return Ok(Some(symbol));
            }
            index += count as usize;
            first += count;
            first <<= 1;
        }
        Err(Error::Format)
    }

    /// Discards bits up to the next byte boundary (end of a DEFLATE block).
    pub fn align(&mut self) {
        let drop = self.len % 8;
        self.bits >>= drop;
        self.len -= drop;
    }

    /// Whole bytes still buffered after alignment.
    pub fn aligned_len_bytes(&self) -> usize {
        self.len as usize / 8
    }

    /// Hands whole buffered bytes back to the reader after alignment, so the
    /// ZIP layer can keep parsing the next entry from the same stream.
    pub fn unread_aligned(&mut self, reader: &mut Reader) {
        if self.len == 0 {
            return;
        }
        self.align();
        let count = self.len as usize / 8;
        let mut bytes = Vec::with_capacity(count);
        for _ in 0..count {
            bytes.push((self.bits & 0xff) as u8);
            self.bits >>= 8;
        }
        self.len = 0;
        reader.push_front(&bytes);
    }
}

/// Result of one [`Inflater::step`] call.
pub enum Step {
    /// Progressed as far as buffered input allows; feed more bytes.
    NeedInput,
    /// Final block consumed; no further input will be read.
    Finished,
}

/// Resumable sub-state of the DEFLATE state machine. Each phase returns to
/// its start (with saved indices) when input runs short, so the whole parse
/// survives arbitrary chunk boundaries.
enum Phase {
    BlockHeader,
    StoredLen,
    StoredData { remaining: u32 },
    DynHeader,
    DynClens { index: usize },
    DynCodeLen,
    DynRepeat { sym: u8 },
    Data,
    LenExtra { sym: u16 },
    DistSym,
    DistExtra,
    Finished,
}

/// One DEFLATE stream: output bytes, running CRC-32, and decoded size, with
/// a hard cap (`max_size`) that fails the stream as `TooLarge` when exceeded.
pub struct Inflater {
    bits: BitReader,
    phase: Phase,
    /// Final-block flag of the block currently being parsed.
    bfinal: bool,
    lencode: Huffman,
    distcode: Huffman,
    clcode: Huffman,
    cl_lens: [u8; 19],
    clen_count: usize,
    /// Combined literal/distance code lengths while decoding the dynamic header.
    lens: [u8; MAX_CODES],
    hlit: usize,
    hdist: usize,
    /// Write cursor into `lens` while decoding the dynamic header.
    lens_index: usize,
    /// Most recent code length written to `lens` (what repeat symbol 16 repeats).
    prev_len: u8,
    /// Length-symbol payload awaiting its distance symbol.
    pending_len: u32,
    /// Distance symbol awaiting its extra bits.
    pending_dist_sym: u16,
    pub out: Vec<u8>,
    pub crc: u32,
    pub size: u64,
    max_size: u64,
}

impl Inflater {
    pub fn new(max_size: u64) -> Self {
        Self {
            bits: BitReader::new(),
            phase: Phase::BlockHeader,
            bfinal: false,
            lencode: Huffman::empty(),
            distcode: Huffman::empty(),
            clcode: Huffman::empty(),
            cl_lens: [0; 19],
            clen_count: 0,
            lens: [0; MAX_CODES],
            hlit: 0,
            hdist: 0,
            lens_index: 0,
            prev_len: 0,
            pending_len: 0,
            pending_dist_sym: 0,
            out: Vec::new(),
            crc: 0xffff_ffff,
            size: 0,
            max_size,
        }
    }

    pub fn bits_mut(&mut self) -> &mut BitReader {
        &mut self.bits
    }

    fn push_byte(&mut self, byte: u8) -> Result<(), Error> {
        if self.size >= self.max_size {
            return Err(Error::TooLarge);
        }
        self.out.push(byte);
        self.crc = crc32::update_byte(self.crc, byte);
        self.size += 1;
        Ok(())
    }

    fn build_fixed(&mut self) -> Result<(), Error> {
        let mut litlen = [0u8; MAX_LITLEN_CODES];
        for (symbol, len) in litlen.iter_mut().enumerate() {
            *len = match symbol {
                0..=143 => 8,
                144..=255 => 9,
                256..=279 => 7,
                _ => 8,
            };
        }
        let dist = [5u8; MAX_DIST_CODES];
        self.lencode = Huffman::build(&litlen)?;
        self.distcode = Huffman::build(&dist)?;
        Ok(())
    }

    fn next_block_phase(&self) -> Phase {
        if self.bfinal {
            Phase::Finished
        } else {
            Phase::BlockHeader
        }
    }

    /// Parses until input is exhausted or the final block ends.
    pub fn step(&mut self, reader: &mut Reader) -> Result<Step, Error> {
        loop {
            match self.phase {
                Phase::BlockHeader => {
                    let Some(value) = self.bits.read(reader, 3) else {
                        return Ok(Step::NeedInput);
                    };
                    self.bfinal = value & 1 != 0;
                    match value >> 1 {
                        0 => {
                            self.bits.align();
                            self.phase = Phase::StoredLen;
                        }
                        1 => {
                            self.build_fixed()?;
                            self.phase = Phase::Data;
                        }
                        2 => {
                            self.phase = Phase::DynHeader;
                        }
                        _ => return Err(Error::Format),
                    }
                }
                Phase::StoredLen => {
                    let Some(value) = self.bits.read(reader, 32) else {
                        return Ok(Step::NeedInput);
                    };
                    let len = (value & 0xffff) as u16;
                    let nlen = (value >> 16) as u16;
                    if len != !nlen {
                        return Err(Error::Format);
                    }
                    if len == 0 {
                        self.phase = self.next_block_phase();
                    } else {
                        self.phase = Phase::StoredData {
                            remaining: len as u32,
                        };
                    }
                }
                Phase::StoredData { mut remaining } => {
                    while remaining > 0 {
                        let Some(byte) = self.bits.read(reader, 8) else {
                            self.phase = Phase::StoredData { remaining };
                            return Ok(Step::NeedInput);
                        };
                        self.push_byte(byte as u8)?;
                        remaining -= 1;
                    }
                    self.phase = self.next_block_phase();
                }
                Phase::DynHeader => {
                    let Some(value) = self.bits.read(reader, 14) else {
                        return Ok(Step::NeedInput);
                    };
                    let hlit = (value & 0x1f) as usize + 257;
                    let hdist = ((value >> 5) & 0x1f) as usize + 1;
                    let hclen = ((value >> 10) & 0xf) as usize + 4;
                    if hlit > 286 || hdist > 30 {
                        return Err(Error::Format);
                    }
                    self.hlit = hlit;
                    self.hdist = hdist;
                    self.clen_count = hclen;
                    self.cl_lens = [0; 19];
                    self.lens = [0; MAX_CODES];
                    self.phase = Phase::DynClens { index: 0 };
                }
                Phase::DynClens { mut index } => {
                    const ORDER: [usize; 19] = [
                        16, 17, 18, 0, 8, 7, 9, 6, 10, 5, 11, 4, 12, 3, 13, 2, 14, 1, 15,
                    ];
                    while index < self.clen_count {
                        let Some(value) = self.bits.read(reader, 3) else {
                            self.phase = Phase::DynClens { index };
                            return Ok(Step::NeedInput);
                        };
                        self.cl_lens[ORDER[index]] = value as u8;
                        index += 1;
                    }
                    self.clcode = Huffman::build(&self.cl_lens)?;
                    self.lens_index = 0;
                    self.prev_len = 0;
                    self.phase = Phase::DynCodeLen;
                }
                Phase::DynCodeLen => {
                    let total = self.hlit + self.hdist;
                    if self.lens_index >= total {
                        self.lencode = Huffman::build(&self.lens[..self.hlit])?;
                        self.distcode = Huffman::build(&self.lens[self.hlit..total])?;
                        self.phase = Phase::Data;
                        continue;
                    }
                    let Some(symbol) = self.bits.decode(reader, &self.clcode)? else {
                        return Ok(Step::NeedInput);
                    };
                    match symbol {
                        0..=15 => {
                            if self.lens_index >= MAX_CODES {
                                return Err(Error::Format);
                            }
                            self.lens[self.lens_index] = symbol as u8;
                            self.prev_len = symbol as u8;
                            self.lens_index += 1;
                        }
                        16..=18 => {
                            if symbol == 16 && self.lens_index == 0 {
                                return Err(Error::Format);
                            }
                            self.phase = Phase::DynRepeat { sym: symbol as u8 };
                        }
                        _ => return Err(Error::Format),
                    }
                }
                Phase::DynRepeat { sym } => {
                    let (extra_bits, base) = match sym {
                        16 => (2u8, 3usize),
                        17 => (3u8, 3usize),
                        18 => (7u8, 11usize),
                        _ => return Err(Error::Format),
                    };
                    let Some(extra) = self.bits.read(reader, extra_bits) else {
                        return Ok(Step::NeedInput);
                    };
                    let count = base + extra as usize;
                    let total = self.hlit + self.hdist;
                    if self.lens_index + count > total || self.lens_index + count > MAX_CODES {
                        return Err(Error::Format);
                    }
                    let value = if sym == 16 { self.prev_len } else { 0 };
                    for _ in 0..count {
                        self.lens[self.lens_index] = value;
                        self.lens_index += 1;
                    }
                    self.prev_len = value;
                    self.phase = Phase::DynCodeLen;
                }
                Phase::Data => {
                    let Some(symbol) = self.bits.decode(reader, &self.lencode)? else {
                        return Ok(Step::NeedInput);
                    };
                    match symbol {
                        0..=255 => self.push_byte(symbol as u8)?,
                        256 => {
                            self.phase = self.next_block_phase();
                        }
                        257..=285 => {
                            self.phase = Phase::LenExtra { sym: symbol };
                        }
                        _ => return Err(Error::Format),
                    }
                }
                Phase::LenExtra { sym } => {
                    let (base, extra_bits) = length_table(sym)?;
                    let Some(extra) = self.bits.read(reader, extra_bits) else {
                        return Ok(Step::NeedInput);
                    };
                    self.pending_len = base + extra;
                    self.phase = Phase::DistSym;
                }
                Phase::DistSym => {
                    let Some(symbol) = self.bits.decode(reader, &self.distcode)? else {
                        return Ok(Step::NeedInput);
                    };
                    if symbol > 29 {
                        return Err(Error::Format);
                    }
                    self.pending_dist_sym = symbol;
                    self.phase = Phase::DistExtra;
                }
                Phase::DistExtra => {
                    let (base, extra_bits) = distance_table(self.pending_dist_sym)?;
                    let Some(extra) = self.bits.read(reader, extra_bits) else {
                        return Ok(Step::NeedInput);
                    };
                    let distance = base + extra;
                    if distance == 0 || distance as usize > self.out.len() {
                        return Err(Error::Format);
                    }
                    let distance = distance as usize;
                    for _ in 0..self.pending_len {
                        let byte = self.out[self.out.len() - distance];
                        self.push_byte(byte)?;
                    }
                    self.phase = Phase::Data;
                }
                Phase::Finished => return Ok(Step::Finished),
            }
        }
    }
}

/// `(base, extra_bits)` for length symbols 257..=285.
fn length_table(symbol: u16) -> Result<(u32, u8), Error> {
    let value = match symbol {
        257 => (3, 0),
        258 => (4, 0),
        259 => (5, 0),
        260 => (6, 0),
        261 => (7, 0),
        262 => (8, 0),
        263 => (9, 0),
        264 => (10, 0),
        265 => (11, 1),
        266 => (13, 1),
        267 => (15, 1),
        268 => (17, 1),
        269 => (19, 2),
        270 => (23, 2),
        271 => (27, 2),
        272 => (31, 2),
        273 => (35, 3),
        274 => (43, 3),
        275 => (51, 3),
        276 => (59, 3),
        277 => (67, 4),
        278 => (83, 4),
        279 => (99, 4),
        280 => (115, 4),
        281 => (131, 5),
        282 => (163, 5),
        283 => (195, 5),
        284 => (227, 5),
        285 => (258, 0),
        _ => return Err(Error::Format),
    };
    Ok(value)
}

/// `(base, extra_bits)` for distance symbols 0..=29.
fn distance_table(symbol: u16) -> Result<(u32, u8), Error> {
    let value = match symbol {
        0 => (1, 0),
        1 => (2, 0),
        2 => (3, 0),
        3 => (4, 0),
        4 => (5, 1),
        5 => (7, 1),
        6 => (9, 2),
        7 => (13, 2),
        8 => (17, 3),
        9 => (25, 3),
        10 => (33, 4),
        11 => (49, 4),
        12 => (65, 5),
        13 => (97, 5),
        14 => (129, 6),
        15 => (193, 6),
        16 => (257, 7),
        17 => (385, 7),
        18 => (513, 8),
        19 => (769, 8),
        20 => (1025, 9),
        21 => (1537, 9),
        22 => (2049, 10),
        23 => (3073, 10),
        24 => (4097, 11),
        25 => (6145, 11),
        26 => (8193, 12),
        27 => (12289, 12),
        28 => (16385, 13),
        29 => (24577, 13),
        _ => return Err(Error::Format),
    };
    Ok(value)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::crc32;

    fn hex(text: &str) -> Vec<u8> {
        let bytes: Vec<u8> = text
            .bytes()
            .filter(|byte| !byte.is_ascii_whitespace())
            .collect();
        bytes
            .chunks(2)
            .map(|pair| u8::from_str_radix(core::str::from_utf8(pair).unwrap(), 16).unwrap())
            .collect()
    }

    const DYNAMIC_DEFLATE_HEX: &str =
        "95575b6ec3300cbb8aae1663413a20dd0a2c5f39fddaa4b1248ab25d60f5f2b2\
9ea4242fd3fd3e2d7591326fd3eba717dbedb91e8bb8e7d3fab84dc7f27a7efe\
9987e71bb3f96b5eb749171014769a4bb309bf32af5415ea0baacde5fcf8fb5e\
7f7f8c0b874dd7e3fd7973fdcc375180ff178c61110a66bdbf30d9d867e25851\
81e11d0fa06a3fc576a3e2dc56ffa9ab46cf0260a289f3c2931838e57ac7d59c\
eb654fc9e340d05720e2971477071ea37efe15dc561f42a2de2e5bd871892456\
a257480d6b2001ae214d9a1c6b92a74b0d5d2f421261c2f9deb50c92c7d9e8d2\
6a39c2982c41b08f59e25c95ef44d2f26301db6287372e014ed5cb43c50ab347\
b8d4a4a6b5382a2334a7a91416504527e19aad4590b33cf8bd722bd58dcb2cba\
0191103b9e64a5bc6e6de453b3eac548405fe4aab15034dd0ce41eed256132c0\
43e3638b67c87b89dc472e0a237d4a46db0c875aa66d9c3640b4a17a06351b44\
ecf8357aa768dc3d4073887513c12436fbd04c9123391d11b0a0d199200d1bf2\
3cce8625a94b69daa05491728733031f7122d9c8fe8f2b882b0bb48cb96a1802\
d4688643255e279e71dab826977479de457ba5b637c8218e004eed9ef5f12ce9\
06d86ecc836f122a4b6374c629c2908cd71676806aa20feb462163eed05809f8\
247d6aef1c8678421dda9361d910dbe86d4fc7c92c94c23c39abb861df518097\
ae7014880a8577713c5cc6cfc8592f3e6bf73a68e0424f8e06db9106bddaede8\
9358d79dd1fd84a2edaf07817f";

    fn run_inflate(bytes: &[u8], chunk: usize) -> Inflater {
        let mut reader = Reader::new();
        let mut inflater = Inflater::new(1 << 20);
        for piece in bytes.chunks(chunk) {
            reader.buf.extend_from_slice(piece);
            match inflater.step(&mut reader).unwrap() {
                Step::NeedInput => {}
                Step::Finished => return inflater,
            }
        }
        match inflater.step(&mut reader).unwrap() {
            Step::Finished => inflater,
            Step::NeedInput => panic!("inflate did not finish"),
        }
    }

    #[test]
    fn inflates_dynamic_huffman_stream_in_tiny_chunks() {
        let compressed = hex(DYNAMIC_DEFLATE_HEX);
        let inflater = run_inflate(&compressed, 7);
        assert_eq!(inflater.size, 4197);
        assert_eq!(crc32::finish(inflater.crc), 0x6994_9ab6);
        assert_eq!(inflater.out.len(), 4197);
        assert!(inflater.out.starts_with(b"gammagammagamma"));
    }

    #[test]
    fn inflates_stored_block() {
        let stream = [0x01u8, 0x05, 0x00, 0xfa, 0xff, b'h', b'e', b'l', b'l', b'o'];
        let inflater = run_inflate(&stream, 1);
        assert_eq!(inflater.out, b"hello");
        assert_eq!(
            crc32::finish(inflater.crc),
            crc32::finish(crc32::update(0xffff_ffff, b"hello"))
        );
    }

    #[test]
    fn rejects_oversubscribed_huffman() {
        let lengths = [3u8, 3, 3, 3, 3, 3, 3, 3, 3];
        assert_eq!(Huffman::build(&lengths).err(), Some(Error::Format));
    }
}
