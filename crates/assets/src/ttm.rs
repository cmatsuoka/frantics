//! `.TTM` — page-movie scene-object scripts: container chunks and the
//! `TT3` record stream.
//!
//! The stream walker reproduces the format's width-validation machinery:
//! per-file pace-byte grid (`0x7f` skipping with data guards), probe-
//! selected `n1` widths, and pair-aware deep scans for `sk` records.
//! Pages terminate on exact `f0 0f` and 3-byte `f0 XX 0f` markers; the
//! walk succeeds when `PAG:` pages were acted and the stream ends on its
//! last byte.

use alloc::vec;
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

const K_PROBE: usize = 6;
const K_DEEP: usize = 64;
/// Stack budget for nested n1 probe recursion; shipped streams stay below it.
const MAX_PROBE_DEPTH: usize = 256;
const RESOURCE_FORM: u16 = 0x1111;
const SK_WORD_2012: u16 = 0x2012;
const ARRAY_AF1F: u16 = 0xAF1F;
const ARRAY_AF2F: u16 = 0xAF2F;
const TERM_EXACT: u16 = 0x0FF0;
const MOTIF: [u8; 4] = [0x12, 0x20, 0x84, 0x00];
const GUARD_83: [u8; 2] = [0x83, 0x00];
const TERM_PAIR: [u8; 2] = [0xF0, 0x0F];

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
    /// String record: text decoded with pace bytes dropped.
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
    /// Parse a `.TTM` payload and walk its stream. The walk enforces the
    /// format's full width-validation algorithm and consumes the stream
    /// byte-exactly.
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
        let mut walker = Walker::new(&tt3.data, page_count as usize);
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

fn low_nibble_ok(byte: u8) -> bool {
    let nibble = byte & 0xF;
    nibble == 0 || nibble == 1 || (2..=7).contains(&nibble) || nibble == 0xF
}

/// 3-byte TERM form: `f0 XX 0f` with XX != 0f.
fn is_variant(term: &[u8], pos: usize) -> bool {
    term[pos] == 0xF0 && term.get(pos + 2) == Some(&0x0F) && term[pos + 1] != 0x0F
}

/// One TT3 stream with its pace grid; widths are decided per record.
struct Walker<'a> {
    t3: &'a [u8],
    n: usize,
    /// Positions holding a `0x7f` byte (stride-run membership checks).
    seven: Vec<bool>,
    /// Dominant residue C — `pos mod 128` of a strict 0x7f majority.
    grid: Option<usize>,
    /// Probe outcomes by start position (`0` unknown, `1` true, `2` false).
    probe_memo: Vec<u8>,
    depth_overflow: bool,
}

impl<'a> Walker<'a> {
    fn new(t3: &'a [u8], n: usize) -> Self {
        let mut counts = [0u32; 128];
        let mut order: Vec<usize> = Vec::new();
        let mut total = 0usize;
        let mut seven = vec![false; t3.len()];
        for (pos, &byte) in t3.iter().enumerate() {
            if byte == 0x7F {
                seven[pos] = true;
                if counts[pos % 128] == 0 {
                    order.push(pos % 128);
                }
                counts[pos % 128] += 1;
                total += 1;
            }
        }
        // Dominant residue with a strict majority; ties keep first-seen order.
        let grid = order
            .iter()
            .copied()
            .max_by_key(|residue| counts[*residue])
            .filter(|residue| counts[*residue] as usize * 2 > total);
        Self {
            t3,
            n,
            seven,
            grid,
            probe_memo: vec![0; t3.len() + 1],
            depth_overflow: false,
        }
    }

    fn len(&self) -> usize {
        self.t3.len()
    }

    /// A cadence byte written as the distance to the next `8N 00` tool
    /// shape instead of the usual `7f` constant; it always follows a
    /// `7f` pace exactly 128 bytes earlier.
    fn value_pace(&self, pos: usize) -> bool {
        if pos < 128 || self.t3[pos] == 0x00 || self.t3[pos] == 0x7F {
            return false;
        }
        if self.t3[pos - 1] == 0xF0 {
            return false;
        }
        if self.t3[pos - 128] != 0x7F {
            return false;
        }
        let value = self.t3[pos] as usize;
        let limit = core::cmp::min(self.len(), pos + 1 + value + 2);
        let mut cursor = pos + 1;
        while cursor + 1 < limit {
            if (self.t3[cursor] == 0x83 || self.t3[cursor] == 0x84 || self.t3[cursor] == 0x85)
                && self.t3[cursor + 1] == 0x00
            {
                return cursor - (pos + 1) == value;
            }
            cursor += 1;
        }
        false
    }

    /// Read a word starting at `pos`, hopping eligible pace sites.
    fn read_word(&self, pos: usize, in_window: bool) -> (u16, usize) {
        let mut bytes = [0u8; 2];
        let mut got = 0usize;
        let mut cursor = pos;
        while got < 2 && cursor < self.len() {
            if self.eligible(cursor, in_window) {
                cursor += 1;
                continue;
            }
            bytes[got] = self.t3[cursor];
            got += 1;
            cursor += 1;
        }
        (u16::from_le_bytes(bytes), cursor)
    }

    /// Skippable pace site: on-grid hops win over every data guard;
    /// off-grid hops need stride-128 run membership and are suppressed
    /// inside an n1 consume window.
    fn eligible(&self, pos: usize, in_window: bool) -> bool {
        if self.t3[pos] != 0x7F {
            return self.value_pace(pos);
        }
        let on_grid = self.grid.map_or(false, |grid| pos % 128 == grid);
        if !on_grid {
            if pos >= 4 && self.t3[pos - 4..pos] == MOTIF {
                return false;
            }
            if pos >= 2 && self.t3[pos - 2..pos] == GUARD_83 {
                return false;
            }
            let next = self.seven.get(pos + 128).copied().unwrap_or(false);
            let prev = pos >= 128 && self.seven[pos - 128];
            if next || prev {
                return !in_window;
            }
            return false;
        }
        if pos >= 4 && self.t3[pos - 4..pos] == MOTIF {
            return false;
        }
        if pos >= 2 && self.t3[pos - 2..pos] == GUARD_83 {
            // Shape `83 00 7f ?? ?? f0 0f`: pace landing directly before
            // the marker is still pace.
            return self.t3.get(pos + 3..pos + 5) == Some(&TERM_PAIR);
        }
        true
    }

    /// Consume `w` countable bytes, hopping eligible sites, clamped to the
    /// stream end.
    fn advance(&self, mut pos: usize, w: usize, window: Option<(usize, usize)>) -> usize {
        let mut count = 0;
        while count < w {
            if pos >= self.len() {
                return self.len();
            }
            let in_window = window.map_or(false, |(start, end)| start <= pos && pos < end);
            pos += 1;
            if !self.eligible(pos - 1, in_window) {
                count += 1;
            }
        }
        pos
    }

    /// Collect the countable (non-pace-site) bytes in a physical range.
    fn collect_range(&self, mut pos: usize, end: usize, window: Option<(usize, usize)>) -> Vec<u8> {
        let mut bytes = Vec::new();
        while pos < end {
            let in_window = window.map_or(false, |(start, stop)| start <= pos && pos < stop);
            if self.eligible(pos, in_window) {
                pos += 1;
            } else {
                bytes.push(self.t3[pos]);
                pos += 1;
            }
        }
        bytes
    }

    /// Depth-limited clean-parse probe: success when a TERM is acted, the
    /// depth of records parses, or the stream ends exactly after a record.
    fn probe(&mut self, pos: usize) -> bool {
        self.probe_at(pos, 0)
    }

    fn probe_at(&mut self, pos: usize, depth: usize) -> bool {
        if self.depth_overflow {
            return false;
        }
        if depth > MAX_PROBE_DEPTH {
            self.depth_overflow = true;
            return false;
        }
        if pos >= self.probe_memo.len() {
            return true;
        }
        match self.probe_memo[pos] {
            1 => true,
            2 => false,
            _ => {
                let result = self.probe0(pos, depth);
                self.probe_memo[pos] = if result { 1 } else { 2 };
                result
            }
        }
    }

    fn probe0(&mut self, mut pos: usize, depth: usize) -> bool {
        let len = self.len();
        let mut records = 0;
        while records < K_PROBE && pos < len {
            while pos < len && self.eligible(pos, false) {
                pos += 1;
            }
            if pos + 2 > len {
                return false;
            }
            let (opcode, _) = self.read_word(pos, false);
            if opcode == TERM_EXACT || is_variant(self.t3, pos) {
                return true;
            }
            let Some(end) = self.step(opcode, pos, depth) else {
                return false;
            };
            pos = end;
            if pos > len {
                return false;
            }
            records += 1;
        }
        true
    }

    fn sk_width(&self, opcode: u16, pos: usize) -> usize {
        let lo = opcode & 0xF;
        let mut w = 2 + 2 * lo as usize;
        if opcode == SK_WORD_2012 {
            w = 5;
        } else if lo == 4 && self.sk_has_85(pos) {
            w = 8;
        }
        w
    }

    fn sk_has_85(&self, pos: usize) -> bool {
        let (_, body) = self.read_word(pos, false);
        body + 3 <= self.len() && body + 4 <= self.len() && self.t3[body + 3] == 0x85
    }

    fn sk_trusted(&self, opcode: u16, pos: usize) -> bool {
        opcode == SK_WORD_2012 || (opcode & 0xF == 4 && self.sk_has_85(pos))
    }

    /// Clean-parse probe with static widths (no nested selection): returns
    /// `(failed, first swallowed exact pair position)`.
    fn deep(&self, pos: usize, interior: bool) -> (bool, Option<usize>) {
        let len = self.len();
        let mut pos = pos;
        let mut records = 0;
        while records < K_DEEP && pos < len {
            while pos < len && self.eligible(pos, false) {
                pos += 1;
            }
            if pos + 2 > len {
                return (true, None);
            }
            let (opcode, _) = self.read_word(pos, false);
            if opcode == TERM_EXACT || is_variant(self.t3, pos) {
                return (false, None);
            }
            let start = pos;
            let Some(end) = self.step_static(opcode, pos) else {
                return (true, None);
            };
            pos = end;
            if pos > len {
                return (true, None);
            }
            if interior {
                let mut cursor = start;
                while cursor + 1 < pos {
                    if self.t3[cursor] == 0xF0 && self.t3[cursor + 1] == 0x0F {
                        return (false, Some(cursor));
                    }
                    cursor += 1;
                }
            }
            if pos < len && self.t3[pos - 1] == 0xF0 && self.t3[pos] == 0x0F {
                return (false, Some(pos - 1));
            }
            records += 1;
        }
        (false, None)
    }

    fn deep_clean(&self, start: usize, w: usize, interior: bool) -> bool {
        let (failed, pair) = self.deep(self.advance(start, w, None), interior);
        !failed && pair.is_none()
    }

    /// n1 width: probe-selected 4 or 5, tie falls to the b1 default with
    /// an immediately-swallowed-marker fix-up.
    fn n1_width(&mut self, pos: usize) -> usize {
        let len = self.len();
        let (_, body) = self.read_word(pos, false);
        let (operand, _) = self.read_word(body, true);
        let end4 = self.advance(pos, 4, Some((body, body + 8)));
        let end5 = self.advance(pos, 5, Some((body, body + 9)));
        if end5 > len {
            return 4;
        }
        let ok4 = self.probe(end4);
        let ok5 = self.probe(end5);
        let default = if operand >> 8 != 0 { 5 } else { 4 };
        if ok4 && !ok5 {
            return 4;
        }
        if ok5 && !ok4 {
            return 5;
        }
        let mut w = default;
        let (_, pair) = self.deep(pos, true);
        if let Some(q) = pair {
            if pos + w <= q && q <= pos + w + 4 {
                for candidate in [5usize, 4] {
                    if self.advance(pos, candidate, None) <= q && self.deep_clean(pos, candidate, true) {
                        w = candidate;
                        break;
                    }
                }
            }
        }
        w
    }

    /// sk width: trusted forms keep default (±1 rescue); otherwise the
    /// pair-aware lookahead cascade decides.
    fn sk_width_decide(&mut self, pos: usize, opcode: u16) -> usize {
        let w = self.sk_width(opcode, pos);
        let ok = self.probe(self.advance(pos, w, None));
        if self.sk_trusted(opcode, pos) {
            if !ok {
                for candidate in [w.wrapping_sub(1), w + 1] {
                    if (2..=16).contains(&candidate) && self.probe(self.advance(pos, candidate, None)) {
                        return candidate;
                    }
                }
            }
            return w;
        }
        // Own record span first: an exact pair inside the default span is
        // the earliest marker the record must end before.
        let end = self.advance(pos, w, None);
        let mut own = None;
        let mut cursor = pos;
        while cursor + 1 < end {
            if self.t3[cursor] == 0xF0 && self.t3[cursor + 1] == 0x0F {
                own = Some(cursor);
                break;
            }
            cursor += 1;
        }
        let (failed, mut pair) = self.deep(pos, true);
        if let Some(own) = own {
            if pair.map_or(true, |q| own < q) {
                pair = Some(own);
            }
        }
        if let Some(q) = pair {
            let mut candidate = 16;
            while candidate >= 2 {
                if self.advance(pos, candidate, None) <= q && self.deep_clean(pos, candidate, true) {
                    return candidate;
                }
                candidate -= 1;
            }
        }
        if pair.is_some() || failed {
            for candidate in [w.wrapping_sub(1), w + 1, 9usize] {
                if (2..=16).contains(&candidate)
                    && candidate != w
                    && self.deep_clean(pos, candidate, false)
                {
                    return candidate;
                }
            }
        }
        if pair.is_none() && failed {
            let mut candidate = 16;
            while candidate >= 2 {
                if candidate != w && self.deep_clean(pos, candidate, false) {
                    return candidate;
                }
                candidate -= 1;
            }
        }
        if !ok {
            for candidate in [w.wrapping_sub(1), w + 1] {
                if (2..=16).contains(&candidate) && self.probe(self.advance(pos, candidate, None)) {
                    return candidate;
                }
            }
        }
        w
    }

    /// Probe-mode record stepping: nested n1 width selection with the
    /// recursive probe. Returns `None` for a probe failure condition.
    fn step(&mut self, opcode: u16, pos: usize, depth: usize) -> Option<usize> {
        let len = self.len();
        let (_, body) = self.read_word(pos, false);
        let lo = opcode & 0xF;
        match lo {
            0 => Some(self.advance(pos, 2, None)),
            1 => {
                if body + 2 > len {
                    return None;
                }
                let (operand, _) = self.read_word(body, true);
                let end4 = self.advance(pos, 4, Some((body, body + 8)));
                let end5 = self.advance(pos, 5, Some((body, body + 9)));
                if end4 >= len {
                    return Some(end4);
                }
                let ok4 = self.probe_at(end4, depth + 1);
                let ok5 = self.probe_at(end5, depth + 1);
                let default = if operand >> 8 != 0 { 5 } else { 4 };
                let width = if ok4 && !ok5 {
                    4
                } else if ok5 && !ok4 {
                    5
                } else {
                    default
                };
                Some(self.advance(pos, width, Some((pos, pos + width))))
            }
            2..=7 => Some(self.advance(pos, self.sk_width(opcode, pos), None)),
            0xF if opcode == ARRAY_AF1F || opcode == ARRAY_AF2F => {
                if body + 2 > len {
                    return None;
                }
                let (count, _) = self.read_word(body, true);
                Some(self.advance(pos, 4 + 4 * count as usize, None))
            }
            0xF => {
                let nul = self.find_nul(body)?;
                let extra = usize::from(nul + 1 < len && self.t3[nul + 1] == 0);
                Some(nul + 1 + extra)
            }
            _ => None,
        }
    }

    /// Static-width stepping (deep-scan mode): fixed n1/sk widths, no
    /// nested selection.
    fn step_static(&self, opcode: u16, pos: usize) -> Option<usize> {
        let len = self.len();
        let (_, body) = self.read_word(pos, false);
        let lo = opcode & 0xF;
        match lo {
            0 => Some(self.advance(pos, 2, None)),
            1 => {
                if body + 2 > len {
                    return None;
                }
                let (operand, _) = self.read_word(body, true);
                let width = if opcode == RESOURCE_FORM {
                    4
                } else if operand >> 8 != 0 {
                    5
                } else {
                    4
                };
                Some(self.advance(pos, width, Some((pos, pos + width))))
            }
            2..=7 => Some(self.advance(pos, self.sk_width(opcode, pos), None)),
            0xF if opcode == ARRAY_AF1F || opcode == ARRAY_AF2F => {
                if body + 2 > len {
                    return None;
                }
                let (count, _) = self.read_word(body, true);
                Some(self.advance(pos, 4 + 4 * count as usize, None))
            }
            0xF => {
                let nul = self.find_nul(body)?;
                let extra = usize::from(nul + 1 < len && self.t3[nul + 1] == 0);
                Some(nul + 1 + extra)
            }
            _ => None,
        }
    }

    fn find_nul(&self, from: usize) -> Option<usize> {
        self.t3.get(from..)?.iter().position(|&b| b == 0).map(|i| from + i)
    }

    /// A single byte with a fatal low nibble may sit between a marker and
    /// the next page's first record; it is stepped over once.
    fn skip_stray(&self, mut pos: usize) -> usize {
        let len = self.len();
        if pos + 1 < len {
            let nibble = self.t3[pos] & 0xF;
            if (8..=14).contains(&nibble) && low_nibble_ok(self.t3[pos + 1]) {
                pos += 1;
            }
        }
        pos
    }

    /// Top-level walk: act `n` term markers, building each page's records.
    fn walk(&mut self) -> Result<Vec<TtmPage>, Error> {
        let len = self.len();
        let (mut pos, mut page) = (0usize, 0usize);
        let mut pages: Vec<TtmPage> = Vec::new();
        let mut current: Vec<TtmRecord> = Vec::new();
        while page < self.n {
            if self.depth_overflow {
                return Err(Error::InvalidFormat);
            }
            while pos < len && self.eligible(pos, false) {
                pos += 1;
            }
            // A stray writer byte can precede a page-leading bind.
            if current.is_empty()
                && pos + 3 < len
                && self.t3[pos] != 0x11
                && self.t3[pos + 1] == 0x11
                && self.t3[pos + 2] == 0x11
            {
                pos += 1;
            }
            if pos + 2 > len {
                return Err(Error::InvalidFormat);
            }
            // A pace byte embedded in the bind opcode word is not data.
            if pos + 4 < len
                && self.t3[pos] == 0x11
                && self.t3[pos + 1] == 0x7F
                && self.t3[pos + 2] == 0x11
            {
                current.push(TtmRecord::Words {
                    opcode: RESOURCE_FORM,
                    payload: alloc::vec![self.t3[pos + 3], self.t3[pos + 4]],
                });
                pos += 5;
                continue;
            }
            let (opcode, body) = self.read_word(pos, false);
            if opcode == TERM_EXACT || is_variant(self.t3, pos) {
                page += 1;
                pages.push(TtmPage {
                    records: core::mem::take(&mut current),
                });
                pos = if opcode == TERM_EXACT { body } else { pos + 3 };
                pos = self.skip_stray(pos);
                continue;
            }
            let lo = opcode & 0xF;
            match lo {
                0 => {
                    current.push(TtmRecord::Words {
                        opcode: normalize(opcode),
                        payload: Vec::new(),
                    });
                    pos = self.advance(pos, 2, None);
                }
                1 => {
                    if body + 2 > len {
                        return Err(Error::InvalidFormat);
                    }
                    let width = self.n1_width(pos);
                    let window = (body, body + width + 8);
                    let end = self.advance(pos, width, Some(window));
                    let payload = self.collect_range(body, end, Some(window));
                    current.push(TtmRecord::Words {
                        opcode: normalize(opcode),
                        payload,
                    });
                    pos = end;
                }
                2..=7 => {
                    let width = self.sk_width_decide(pos, opcode);
                    let end = self.advance(pos, width, None);
                    let payload = self.collect_range(body, end, None);
                    current.push(TtmRecord::Words {
                        opcode: normalize(opcode),
                        payload,
                    });
                    pos = end;
                }
                0xF if opcode == ARRAY_AF1F || opcode == ARRAY_AF2F => {
                    if body + 2 > len {
                        return Err(Error::InvalidFormat);
                    }
                    let (count, _) = self.read_word(body, true);
                    let count = count as usize;
                    let width = 4 + 4 * count;
                    let end = self.advance(pos, width, None);
                    let payload = self.collect_range(body, end, None);
                    // The payload leads with the count field, already read
                    // physically; entries follow as counted pairs.
                    let entries = Self::parse_array(&payload, count)?;
                    current.push(TtmRecord::Array {
                        opcode: normalize(opcode),
                        entries,
                    });
                    pos = end;
                }
                0xF => {
                    let text_end = match self.find_nul(body) {
                        Some(end) => end,
                        None => {
                            return Err(Error::InvalidFormat);
                        }
                    };
                    let mut text = Vec::new();
                    for cursor in body..text_end {
                        if !self.eligible(cursor, false) {
                            text.push(self.t3[cursor]);
                        }
                    }
                    let extra = usize::from(text_end + 1 < len && self.t3[text_end + 1] == 0);
                    current.push(TtmRecord::String {
                        opcode: normalize(opcode),
                        text,
                    });
                    pos = text_end + 1 + extra;
                }
                _ => {
                    return Err(Error::InvalidFormat);
                }
            }
        }
        if self.depth_overflow || pos != len {
            return Err(Error::InvalidFormat);
        }
        Ok(pages)
    }

    /// Array entries: `count` u32-width pairs from the countable payload
    /// after its 2-byte count field.
    fn parse_array(payload: &[u8], count: usize) -> Result<Vec<[u16; 2]>, Error> {
        if payload.len() < 2 + count * 4 {
            return Err(Error::InvalidFormat);
        }
        let entries = &payload[2..2 + count * 4];
        let mut pairs = Vec::with_capacity(count);
        let mut pos = 0usize;
        for _ in 0..count {
            pairs.push([
                u16::from_le_bytes([entries[pos], entries[pos + 1]]),
                u16::from_le_bytes([entries[pos + 2], entries[pos + 3]]),
            ]);
            pos += 4;
        }
        Ok(pairs)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chunk::leaf;

    #[test]
    fn deeply_nested_n1_fails_instead_of_overflowing() {
        let mut stream = Vec::new();
        for _ in 0..(64 * 1024) {
            stream.extend_from_slice(&[0x01, 0x00, 0x00, 0x00]);
        }
        let payload = chunk::encode(&[
            leaf(*b"VER:", VERSION.to_vec()),
            leaf(*b"PAG:", vec![1, 0]),
            leaf(*b"TT3:", stream),
        ]);
        assert_eq!(Ttm::parse(&payload), Err(Error::InvalidFormat));
    }
}
