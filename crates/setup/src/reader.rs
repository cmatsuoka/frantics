//! Growable read buffer for feeding byte streams in arbitrary chunks.

use alloc_lib::vec::Vec;

/// Read cursor over an owned buffer. Bytes already consumed stay in `buf`
/// until [`Reader::compact`] reclaims them, so peeked-ahead data survives
/// compaction boundaries.
pub struct Reader {
    pub buf: Vec<u8>,
    /// First unconsumed byte.
    pub pos: usize,
    /// Total bytes ever consumed; lets callers measure stream progress
    /// across entry boundaries.
    pub consumed: u64,
}

impl Reader {
    pub fn new() -> Self {
        Self {
            buf: Vec::new(),
            pos: 0,
            consumed: 0,
        }
    }

    pub fn available(&self) -> usize {
        self.buf.len() - self.pos
    }

    /// Next unconsumed byte, or `None` at end of buffered input.
    pub fn pull_byte(&mut self) -> Option<u8> {
        if self.pos < self.buf.len() {
            let byte = self.buf[self.pos];
            self.pos += 1;
            self.consumed += 1;
            Some(byte)
        } else {
            None
        }
    }

    /// Borrows the next `n` bytes without copying; `None` if short.
    pub fn take(&mut self, n: usize) -> Option<&[u8]> {
        if self.available() < n {
            return None;
        }
        let start = self.pos;
        self.pos += n;
        self.consumed += n as u64;
        Some(&self.buf[start..self.pos])
    }

    /// Skips up to `n` bytes, returning how many were skipped.
    pub fn skip_up_to(&mut self, n: u64) -> u64 {
        let take = core::cmp::min(self.available() as u64, n) as usize;
        self.pos += take;
        self.consumed += take as u64;
        take as u64
    }

    /// Re-inserts already-consumed bytes ahead of the cursor (used to hand
    /// leftover bits back to the stream after a Huffman read overshoot).
    pub fn push_front(&mut self, bytes: &[u8]) {
        if bytes.is_empty() {
            return;
        }
        let remaining = &self.buf[self.pos..];
        let mut next = Vec::with_capacity(bytes.len() + remaining.len());
        next.extend_from_slice(bytes);
        next.extend_from_slice(remaining);
        self.buf = next;
        self.pos = 0;
    }

    /// Drops fully-consumed prefix bytes once the backlog grows large.
    pub fn compact(&mut self) {
        if self.pos == self.buf.len() {
            self.buf.clear();
            self.pos = 0;
        } else if self.pos >= 4096 {
            self.buf.drain(..self.pos);
            self.pos = 0;
        }
    }
}
