use alloc_lib::vec::Vec;

pub struct Reader {
    pub buf: Vec<u8>,
    pub pos: usize,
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

    pub fn take(&mut self, n: usize) -> Option<&[u8]> {
        if self.available() < n {
            return None;
        }
        let start = self.pos;
        self.pos += n;
        self.consumed += n as u64;
        Some(&self.buf[start..self.pos])
    }

    pub fn skip_up_to(&mut self, n: u64) -> u64 {
        let take = core::cmp::min(self.available() as u64, n) as usize;
        self.pos += take;
        self.consumed += take as u64;
        take as u64
    }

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
