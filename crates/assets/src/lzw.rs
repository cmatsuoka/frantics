//! Windowed-LZW codec used by all archive pixel streams.
//!
//! The format's bit reader is intentionally quirky: it refills a fixed
//! `width`-byte window and discards any unconsumed bits on refill. Both
//! the decoder and the byte-exact encoder reproduce those rules.

use alloc::vec::Vec;

use crate::Error;

pub const CODEC_ID: u8 = 2;
const CLEAR: u16 = 0x100;
const FIRST_FREE: u16 = 0x101;
const MAX_CODES: u16 = 4096;
const TABLE_SIZE: usize = 5003;

/// Decode one framed stream (`codec:u8, output_count:u32le, bits...`).
///
/// Returns an error if the codec id is not 2, the stream is truncated, or
/// the decoded byte count differs from the stored `output-count`.
pub fn decode_stream(stream: &[u8]) -> Result<Vec<u8>, Error> {
    if stream.len() < 5 {
        return Err(Error::Truncated);
    }
    if stream[0] != CODEC_ID {
        return Err(Error::Unsupported);
    }
    let count = u32::from_le_bytes([stream[1], stream[2], stream[3], stream[4]]) as usize;
    let bits = &stream[5..];

    let mut width: u32 = 9;
    let mut mask: u32 = 0x1FF;
    let mut slot: u32 = FIRST_FREE as u32;
    let mut clearflag = false;
    let mut window = [0u8; 16];
    let mut window_len = 0usize;
    let mut bitpos: u32 = 0;
    let mut avail: i32 = 0;
    let mut pos: usize = 0;

    // Dictionary entries store (prefix code, first char) per LZW slot so a
    // code is expanded by walking prefixes backwards; no heap dictionary.
    let mut prefix = [0u16; 4096];
    let mut first_char = [0u8; 4096];
    let mut out: Vec<u8> = Vec::with_capacity(count.min(1 << 24));
    let mut stack = [0u8; 4096];

    // The previous output string is tracked by its slice in `out` rather
    // than re-expanded from its code: a KwKwK code need not be in the dict.
    let mut prev_code: Option<u16> = None;
    let mut prev_first: u8 = 0;
    let mut prev_start: usize = 0;
    let mut prev_len: usize = 0;
    let mut first = true;

    let refill = |width: &mut u32,
                  mask: &mut u32,
                  slot: u32,
                  clearflag: &mut bool,
                  window: &mut [u8; 16],
                  window_len: &mut usize,
                  bitpos: &mut u32,
                  avail: &mut i32,
                  pos: &mut usize|
     -> bool {
        // Width growth is checked before the post-CLEAR reset, matching the
        // format's refill priority.
        if slot > *mask {
            *width += 1;
            *mask = if *width == 12 { 0x1000 } else { (1u32 << *width) - 1 };
        }
        if *clearflag {
            *width = 9;
            *mask = 0x1FF;
            *clearflag = false;
        }
        // Fixed-size window refill: it always reads up to `width` bytes
        // and overwrites the old window, dropping any unconsumed bits.
        let remaining = bits.len() - *pos;
        let f = (*width as usize).min(remaining);
        window[..f].copy_from_slice(&bits[*pos..*pos + f]);
        *window_len = f;
        *pos += f;
        *bitpos = 0;
        if f == 0 {
            return false;
        }
        // Keep `width - 1` spare bits so extraction may span bytes.
        *avail = (f * 8) as i32 - (*width as i32 - 1);
        true
    };

    let fetch = |width: &mut u32,
                 mask: &mut u32,
                 slot: u32,
                 clearflag: &mut bool,
                 window: &mut [u8; 16],
                 window_len: &mut usize,
                 bitpos: &mut u32,
                 avail: &mut i32,
                 pos: &mut usize|
     -> Option<u16> {
        // Fetch priority: pending clear, exhausted window, or table growth
        // trigger a refill; otherwise extract directly from the window.
        if *clearflag || *bitpos as i32 >= *avail || slot > *mask {
            if !refill(
                width, mask, slot, clearflag, window, window_len, bitpos, avail, pos,
            ) {
                return None;
            }
        }
        let xmask = (1u32 << *width) - 1;
        let off = *bitpos & 7;
        let i = (*bitpos >> 3) as usize;
        let b0 = window.get(i).copied().unwrap_or(0) as u32;
        let mut v = b0 >> off;
        if *width > 8 - off && i + 1 < *window_len {
            v |= (window[i + 1] as u32) << (8 - off);
        }
        if *width > 16 - off && i + 2 < *window_len {
            v |= (window[i + 2] as u32) << (16 - off);
        }
        v &= xmask;
        *bitpos += *width;
        Some(v as u16)
    };

    loop {
        let c = match fetch(
            &mut width,
            &mut mask,
            slot,
            &mut clearflag,
            &mut window,
            &mut window_len,
            &mut bitpos,
            &mut avail,
            &mut pos,
        ) {
            Some(code) => code,
            None => break,
        };
        // The first code is emitted as a literal low byte (never CLEAR in
        // shipped streams, but the reader truncates it either way).
        if first {
            let byte = (c & 0xFF) as u8;
            out.push(byte);
            prev_code = Some(c & 0xFF);
            prev_first = byte;
            prev_start = 0;
            prev_len = 1;
            first = false;
            continue;
        }
        if c == CLEAR {
            // Entries >= 0x100 are left stale; they become unreachable
            // because the `c >= slot` test is checked before lookup. The
            // next dictionary add lands on slot 0x100, keeping slots
            // aligned with the encoder's next-free=0x101.
            slot = 0x100;
            clearflag = true;
            continue;
        }
        let entry_start = out.len();
        let entry_len: usize;
        let entry_first: u8;
        if c < 256 {
            out.push(c as u8);
            entry_len = 1;
            entry_first = c as u8;
        } else if (c as u32) >= slot {
            // KwKwK case: the code has not been added yet, so it is the
            // previous entry plus the previous entry's first character.
            out.extend_from_within(prev_start..prev_start + prev_len);
            out.push(prev_first);
            entry_len = prev_len + 1;
            entry_first = prev_first;
        } else {
            let len = expand(c, &prefix, &first_char, &mut stack)?;
            out.extend_from_slice(&stack[..len]);
            entry_len = len;
            entry_first = stack[0];
        }
        // Add `previous + first char of current` once a previous entry
        // exists, stopping at the 12-bit dictionary limit.
        if slot < MAX_CODES as u32 {
            let prev = prev_code.ok_or(Error::InvalidFormat)?;
            prefix[slot as usize] = prev;
            first_char[slot as usize] = entry_first;
            slot += 1;
        }
        prev_code = Some(c);
        prev_first = entry_first;
        prev_start = entry_start;
        prev_len = entry_len;
        // Guard against malformed streams that never reach EOF output.
        if out.len() > count.saturating_add(64) {
            return Err(Error::InvalidFormat);
        }
    }

    if out.len() != count {
        return Err(Error::InvalidFormat);
    }
    Ok(out)
}

/// Expand a dictionary code into `stack`, returning its byte length.
fn expand(
    code: u16,
    prefix: &[u16; 4096],
    first_char: &[u8; 4096],
    stack: &mut [u8; 4096],
) -> Result<usize, Error> {
    let mut len = 0usize;
    let mut x = code as u32;
    while x >= 0x100 {
        if len >= stack.len() {
            return Err(Error::InvalidFormat);
        }
        stack[len] = first_char[x as usize];
        len += 1;
        let p = prefix[x as usize] as u32;
        if p == x {
            return Err(Error::InvalidFormat);
        }
        x = p;
    }
    if len >= stack.len() {
        return Err(Error::InvalidFormat);
    }
    stack[len] = x as u8;
    len += 1;
    stack[..len].reverse();
    Ok(len)
}

// Masks for inserting a code's bits at bit offset 0..7 without touching
// neighbouring bits already present in the block buffer.
const KEEP: [u8; 8] = [0x00, 0x01, 0x03, 0x07, 0x0F, 0x1F, 0x3F, 0x7F];
const SET: [u8; 8] = [0xFF, 0xFE, 0xFC, 0xF8, 0xF0, 0xE0, 0xC0, 0x80];

/// LSB-first bit packer into `width`-byte blocks (8 codes per block).
///
/// Block padding on growth/CLEAR/EOF and the persistent stale tail in `buf`
/// are part of the writer format: the reader discards those bits,
/// but the shipped compressed bytes retain them, so replicate them exactly.
struct Packer {
    width: u32,
    mask: u32,
    bitpos: usize,
    buf: [u8; 16],
    out: Vec<u8>,
    out_count: usize,
    clear_pending: bool,
    next_code: u16,
}

impl Packer {
    fn new() -> Self {
        Self {
            width: 9,
            mask: 0x1FF,
            bitpos: 0,
            buf: [0u8; 16],
            out: Vec::new(),
            out_count: 0,
            clear_pending: false,
            next_code: FIRST_FREE,
        }
    }

    /// Emit one code, or flush to a byte boundary when `code < 0`.
    fn emit(&mut self, code: i32) {
        if code < 0 {
            let n = (self.bitpos + 7) / 8;
            self.out.extend_from_slice(&self.buf[..n]);
            self.out_count += n;
            self.bitpos = 0;
            return;
        }
        let idx = self.bitpos >> 3;
        let off = self.bitpos & 7;
        let mut v = code as u32;
        self.buf[idx] = (self.buf[idx] & KEEP[off]) | ((v << off) as u8 & SET[off]);
        v >>= 8 - off;
        let mut rem = self.width as i32 - (8 - off as i32);
        let mut p = idx + 1;
        if rem > 7 {
            self.buf[p] = (v & 0xFF) as u8;
            p += 1;
            v >>= 8;
            rem -= 8;
        }
        if rem != 0 {
            self.buf[p] = (v & 0xFF) as u8;
        }
        self.bitpos += self.width as usize;
        // A full block (8 codes) is flushed immediately.
        if self.width as usize * 8 == self.bitpos {
            self.out.extend_from_slice(&self.buf[..self.width as usize]);
            self.out_count += self.width as usize;
            self.bitpos = 0;
        }
        // Width growth or a pending CLEAR pad-flushes the partial block;
        // the decoder's mid-window refill then drops the padding.
        if self.next_code as u32 > self.mask || self.clear_pending {
            if self.bitpos > 0 {
                self.out.extend_from_slice(&self.buf[..self.width as usize]);
                self.out_count += self.width as usize;
                self.bitpos = 0;
            }
            if self.clear_pending {
                self.width = 9;
                self.mask = 0x1FF;
                self.clear_pending = false;
            } else {
                self.width += 1;
                self.mask = if self.width == 12 {
                    0x1000
                } else {
                    (1u32 << self.width) - 1
                };
            }
        }
    }
}

/// Encode raw bytes into a framed windowed-LZW stream.
///
/// Encoder behavior includes longest-match
/// LZW, the prime-size open-addressed hash table (5003), the byte-count
/// throttle that may emit mid-stream CLEAR codes, and the block packer.
pub fn encode_stream(raw: &[u8]) -> Vec<u8> {
    let mut pk = Packer::new();
    let mut keys = [u32::MAX; TABLE_SIZE];
    let mut vals = [0u16; TABLE_SIZE];
    let mut first = true;
    let mut pending: u16 = 0;
    let mut n: u32 = 1;
    let mut boundary: u32 = 10_000;
    let mut best: u32 = 0;

    for &u in raw {
        // The first byte (and the first byte after a CLEAR reset) only
        // seeds the pending string; no initial CLEAR is written.
        if first {
            pending = u as u16;
            first = false;
            continue;
        }
        n += 1;
        // Hash key packs (byte, pending code) without collisions; probe
        // backwards with step = 5003 - h (or 1 when h == 0).
        let key = ((u as u32) << 12) | pending as u32;
        let h = (((u as u32) << 4) ^ pending as u32) & 0xFFFF;
        let step = if h == 0 { 1 } else { TABLE_SIZE as u32 - h };
        let mut pos = h as usize;
        let mut matched = false;
        for _ in 0..=TABLE_SIZE {
            if keys[pos] == u32::MAX {
                break;
            }
            if keys[pos] == key {
                pending = vals[pos];
                matched = true;
                break;
            }
            pos = ((pos as u32 + TABLE_SIZE as u32 - step % TABLE_SIZE as u32)
                % TABLE_SIZE as u32) as usize;
        }
        if matched {
            continue;
        }
        pk.emit(pending as i32);
        pending = u as u16;
        if pk.next_code < MAX_CODES {
            keys[pos] = key;
            vals[pos] = pk.next_code;
            pk.next_code += 1;
        } else if n >= boundary {
            // Once the table is full, check every 10000 input bytes whether
            // compression ratio (input<<8 / flushed bytes) stopped improving
            // and reset with a CLEAR if so.
            boundary = n.wrapping_add(10_000);
            let cap = if pk.out_count == 0 {
                0
            } else {
                (n << 8) / pk.out_count as u32
            };
            if cap <= best {
                best = 0;
                keys = [u32::MAX; TABLE_SIZE];
                vals = [0u16; TABLE_SIZE];
                pk.next_code = FIRST_FREE;
                pk.clear_pending = true;
                pk.emit(CLEAR as i32);
            } else {
                best = cap;
            }
        }
    }

    if !first {
        pk.emit(pending as i32);
    }
    pk.emit(-1);

    let mut out = Vec::with_capacity(5 + pk.out.len());
    out.push(CODEC_ID);
    out.extend_from_slice(&(raw.len() as u32).to_le_bytes());
    out.extend_from_slice(&pk.out);
    out
}

/// Alias for [`decode_stream`].
pub fn decode(data: &[u8]) -> Result<Vec<u8>, Error> {
    decode_stream(data)
}

/// Alias for [`encode_stream`].
pub fn encode(data: &[u8]) -> Vec<u8> {
    encode_stream(data)
}
