//! Streaming reader for the ZIP subset used by the resource packs: stored
//! and deflated local entries only (no encryption, no ZIP64), parsed forward
//! from the first local header without seeking to the central directory.
//! Bytes arrive through [`ZipStream::feed`], so a download can be extracted
//! as it streams in, and parsing stops as soon as every wanted entry is found.

use alloc_lib::vec::Vec;

use crate::crc32;
use crate::error::Error;
use crate::inflate::{Inflater, Step};
use crate::reader::Reader;

/// Cap on a single decompressed entry; guards against decompression bombs.
const MAX_ENTRY_SIZE: u64 = 64 * 1024 * 1024;
const LOCAL_HEADER_SIG: [u8; 4] = [0x50, 0x4b, 0x03, 0x04];
/// Signatures that mark "end of local entries": reaching any of them ends
/// the scan successfully.
const CENTRAL_SIG: [u8; 4] = [0x50, 0x4b, 0x01, 0x02];
const EOCD_SIG: [u8; 4] = [0x50, 0x4b, 0x05, 0x06];
const ZIP64_EOCD_SIG: [u8; 4] = [0x50, 0x4b, 0x06, 0x06];
const ZIP64_LOCATOR_SIG: [u8; 4] = [0x50, 0x4b, 0x06, 0x07];
const DATA_DESCRIPTOR_SIG: u32 = 0x0807_4b50;
const DESC_SIG_BYTES: [u8; 4] = [0x50, 0x4b, 0x07, 0x08];
/// crc + compressed size + uncompressed size.
const DESC_BODY_LEN: usize = 12;

/// One extracted archive member: raw name bytes and full payload.
pub struct Entry {
    pub name: Vec<u8>,
    pub data: Vec<u8>,
}

/// How a stored (method 0) entry's end is located. Without the data
/// descriptor flag the sizes are known up front; with it, the payload is
/// scanned byte-by-byte for the descriptor signature.
enum StoredScan {
    Known {
        remaining: u64,
    },
    Descriptor {
        /// Bytes that looked like the start of the signature but did not
        /// complete it; they belong to the payload.
        carry: Vec<u8>,
        /// Bytes collected after a full signature match, pending verification.
        desc: Vec<u8>,
        /// CRC and size at the moment the signature matched; the descriptor
        /// must agree with both, else the "signature" was payload data.
        sig_crc: u32,
        sig_size: u64,
    },
}

/// Forward-only parse position across local entries.
enum State {
    LocalHeader {
        buf: Vec<u8>,
    },
    /// Unwanted entry whose compressed size is known: skip without copying.
    Skip {
        remaining: u64,
    },
    Stored {
        scan: StoredScan,
        wanted: bool,
        name: Vec<u8>,
        crc: u32,
        size: u64,
        expected_crc: u32,
        expected_size: u64,
        data: Vec<u8>,
    },
    Inflate(InflateEntry),
    Done,
}

/// Sub-state of a deflated entry after the deflate stream ends: with the
/// descriptor flag set, three trailing words must be read and checked before
/// the entry is complete.
enum InflateStage {
    Deflate,
    /// First descriptor word, which may be the optional descriptor signature.
    DescFirst,
    DescCrc,
    DescCsize,
    DescUsize,
}

struct InflateEntry {
    inflater: Inflater,
    name: Vec<u8>,
    wanted: bool,
    /// Data-descriptor flag (general purpose bit 3): sizes live in the
    /// trailing descriptor, not the local header.
    bit3: bool,
    expected_crc: u32,
    expected_size: u64,
    compressed_size: u32,
    /// Stream position when this entry's data began; lets the parser derive
    /// the compressed size from consumption once the block ends.
    entry_read_start: u64,
    compressed_bytes: u64,
    stage: InflateStage,
    desc_crc: u32,
    desc_csize: u32,
}

/// Outcome of one state-machine step.
enum Progress {
    /// Consumed a whole entry (or part of a header); keep parsing.
    Progress,
    NeedInput,
    Done,
}

/// Incremental ZIP extractor. Register wanted names with [`ZipStream::want`]
/// before feeding; matching is on lowercased basenames, so directory prefixes
/// and case differences are ignored. With no wants registered, every entry is
/// extracted and the scan runs to the end of the local-entry region.
pub struct ZipStream {
    reader: Reader,
    state: State,
    wanted: Vec<Vec<u8>>,
    found: Vec<bool>,
    entries: Vec<Entry>,
}

impl ZipStream {
    pub fn new() -> Self {
        Self {
            reader: Reader::new(),
            state: State::LocalHeader { buf: Vec::new() },
            wanted: Vec::new(),
            found: Vec::new(),
            entries: Vec::new(),
        }
    }

    /// Registers a wanted entry name (lowercased basename); must be called
    /// before the entry appears in the fed stream.
    pub fn want(&mut self, name: &[u8]) {
        self.wanted.push(basename_lower(name));
        self.found.push(false);
    }

    /// Entries extracted so far, in archive order.
    pub fn entries(&self) -> &[Entry] {
        &self.entries
    }

    /// True when every wanted entry has been found (or, with no wants, when
    /// the local-entry region has been scanned to its end).
    pub fn complete(&self) -> bool {
        if self.wanted.is_empty() {
            matches!(self.state, State::Done)
        } else {
            self.found.iter().all(|&found| found)
        }
    }

    /// Parses buffered input as far as it allows; stops early once every
    /// wanted entry has been found. No-op after completion.
    pub fn feed(&mut self, chunk: &[u8]) -> Result<(), Error> {
        if matches!(self.state, State::Done) {
            return Ok(());
        }
        self.reader.buf.extend_from_slice(chunk);
        loop {
            let mut state = core::mem::replace(&mut self.state, State::Done);
            let result = self.step_state(&mut state);
            self.state = state;
            match result? {
                Progress::Progress => {
                    if self.all_wanted_found() {
                        self.state = State::Done;
                        self.reader.buf.clear();
                        self.reader.pos = 0;
                        return Ok(());
                    }
                }
                Progress::NeedInput => {
                    self.reader.compact();
                    return Ok(());
                }
                Progress::Done => {
                    self.reader.compact();
                    return Ok(());
                }
            }
        }
    }

    /// Validates the outcome after feeding stops: `Format` if the stream ran
    /// to its end without all wants being met, `Truncated` if input simply
    /// stopped mid-entry.
    pub fn finish(&self) -> Result<(), Error> {
        if self.complete() {
            return Ok(());
        }
        if matches!(self.state, State::Done) {
            Err(Error::Format)
        } else {
            Err(Error::Truncated)
        }
    }

    fn all_wanted_found(&self) -> bool {
        !self.wanted.is_empty() && self.found.iter().all(|&found| found)
    }

    fn is_wanted(&self, name: &[u8]) -> bool {
        if self.wanted.is_empty() {
            return true;
        }
        let base = basename_lower(name);
        self.wanted.iter().any(|wanted| *wanted == base)
    }

    fn push_entry(&mut self, name: Vec<u8>, data: Vec<u8>) {
        if !self.wanted.is_empty() {
            let base = basename_lower(&name);
            for (index, wanted) in self.wanted.iter().enumerate() {
                if *wanted == base {
                    self.found[index] = true;
                }
            }
        }
        self.entries.push(Entry { name, data });
    }

    fn step_state(&mut self, state: &mut State) -> Result<Progress, Error> {
        match state {
            State::LocalHeader { buf } => {
                if buf.len() < 4 {
                    fill_to(buf, &mut self.reader, 4);
                    if buf.len() < 4 {
                        return Ok(Progress::NeedInput);
                    }
                }
                let signature = &buf[..4];
                if signature == LOCAL_HEADER_SIG {
                } else if signature == CENTRAL_SIG
                    || signature == EOCD_SIG
                    || signature == ZIP64_EOCD_SIG
                    || signature == ZIP64_LOCATOR_SIG
                {
                    *state = State::Done;
                    return Ok(Progress::Done);
                } else {
                    return Err(Error::Format);
                }

                if buf.len() < 30 {
                    fill_to(buf, &mut self.reader, 30);
                    if buf.len() < 30 {
                        return Ok(Progress::NeedInput);
                    }
                }
                let name_len = le16(buf, 26) as usize;
                let extra_len = le16(buf, 28) as usize;
                let total = 30 + name_len + extra_len;
                if buf.len() < total {
                    fill_to(buf, &mut self.reader, total);
                    if buf.len() < total {
                        return Ok(Progress::NeedInput);
                    }
                }

                let flags = le16(buf, 6);
                let method = le16(buf, 8);
                let crc = le32(buf, 14);
                let compressed_size = le32(buf, 18);
                let uncompressed_size = le32(buf, 22);
                let name = buf[30..30 + name_len].to_vec();
                let extra = &buf[30 + name_len..total];

                if flags & 1 != 0 {
                    return Err(Error::Unsupported);
                }
                if compressed_size == u32::MAX
                    || uncompressed_size == u32::MAX
                    || extra_has_zip64(extra)
                {
                    return Err(Error::Unsupported);
                }
                let bit3 = flags & 8 != 0;
                let wanted = self.is_wanted(&name);

                match method {
                    0 => {
                        if !bit3 && compressed_size != uncompressed_size {
                            return Err(Error::Format);
                        }
                        if wanted && uncompressed_size as u64 > MAX_ENTRY_SIZE {
                            return Err(Error::TooLarge);
                        }
                        let scan = if bit3 {
                            StoredScan::Descriptor {
                                carry: Vec::new(),
                                desc: Vec::new(),
                                sig_crc: 0,
                                sig_size: 0,
                            }
                        } else {
                            StoredScan::Known {
                                remaining: compressed_size as u64,
                            }
                        };
                        if wanted || bit3 {
                            *state = State::Stored {
                                scan,
                                wanted,
                                name,
                                crc: 0xffff_ffff,
                                size: 0,
                                expected_crc: crc,
                                expected_size: uncompressed_size as u64,
                                data: Vec::new(),
                            };
                        } else {
                            *state = State::Skip {
                                remaining: compressed_size as u64,
                            };
                        }
                    }
                    8 => {
                        if !wanted && !bit3 {
                            *state = State::Skip {
                                remaining: compressed_size as u64,
                            };
                        } else {
                            *state = State::Inflate(InflateEntry {
                                inflater: Inflater::new(MAX_ENTRY_SIZE),
                                name,
                                wanted,
                                bit3,
                                expected_crc: crc,
                                expected_size: uncompressed_size as u64,
                                compressed_size,
                                entry_read_start: self.reader.consumed,
                                compressed_bytes: 0,
                                stage: InflateStage::Deflate,
                                desc_crc: 0,
                                desc_csize: 0,
                            });
                        }
                    }
                    _ => return Err(Error::Unsupported),
                }
                Ok(Progress::Progress)
            }
            State::Skip { remaining } => {
                let skipped = self.reader.skip_up_to(*remaining);
                *remaining -= skipped;
                if *remaining == 0 {
                    *state = State::LocalHeader { buf: Vec::new() };
                    Ok(Progress::Progress)
                } else {
                    Ok(Progress::NeedInput)
                }
            }
            State::Stored {
                scan,
                wanted,
                name,
                crc,
                size,
                expected_crc,
                expected_size,
                data,
            } => match scan {
                StoredScan::Known { remaining } => {
                    if self.reader.available() == 0 {
                        return Ok(Progress::NeedInput);
                    }
                    let available = self.reader.available() as u64;
                    let take = core::cmp::min(available, *remaining) as usize;
                    let chunk = match self.reader.take(take) {
                        Some(chunk) => chunk,
                        None => return Ok(Progress::NeedInput),
                    };
                    *crc = crc32::update(*crc, chunk);
                    *size += take as u64;
                    if *wanted {
                        data.extend_from_slice(chunk);
                    }
                    *remaining -= take as u64;
                    if *remaining != 0 {
                        return Ok(Progress::NeedInput);
                    }
                    if crc32::finish(*crc) != *expected_crc || *size != *expected_size {
                        return Err(Error::Format);
                    }
                    if *wanted {
                        let name = core::mem::take(name);
                        let data = core::mem::take(data);
                        self.push_entry(name, data);
                    }
                    *state = State::LocalHeader { buf: Vec::new() };
                    Ok(Progress::Progress)
                }
                StoredScan::Descriptor {
                    carry,
                    desc,
                    sig_crc,
                    sig_size,
                } => loop {
                    if carry.len() == DESC_SIG_BYTES.len() {
                        if desc.len() < DESC_BODY_LEN {
                            let take =
                                core::cmp::min(DESC_BODY_LEN - desc.len(), self.reader.available());
                            if take == 0 {
                                return Ok(Progress::NeedInput);
                            }
                            let chunk = match self.reader.take(take) {
                                Some(chunk) => chunk,
                                None => return Ok(Progress::NeedInput),
                            };
                            desc.extend_from_slice(chunk);
                            continue;
                        }
                        let desc_crc = le32(desc, 0);
                        let desc_csize = le32(desc, 4);
                        let desc_usize = le32(desc, 8);
                        // A signature found inside stored payload data must
                        // agree with the CRC and size recorded when it matched;
                        // otherwise the bytes were ordinary content.
                        if desc_crc == crc32::finish(*sig_crc)
                            && desc_csize == desc_usize
                            && desc_csize as u64 == *sig_size
                        {
                            if *wanted {
                                let name = core::mem::take(name);
                                let data = core::mem::take(data);
                                self.push_entry(name, data);
                            }
                            *state = State::LocalHeader { buf: Vec::new() };
                            return Ok(Progress::Progress);
                        }
                        let flush = core::mem::take(carry);
                        for flushed in flush {
                            commit_byte(crc, size, *wanted, data, flushed)?;
                        }
                        for flushed in core::mem::take(desc) {
                            commit_byte(crc, size, *wanted, data, flushed)?;
                        }
                        continue;
                    }
                    let Some(byte) = self.reader.pull_byte() else {
                        return Ok(Progress::NeedInput);
                    };
                    if byte == DESC_SIG_BYTES[carry.len()] {
                        carry.push(byte);
                        if carry.len() == DESC_SIG_BYTES.len() {
                            *sig_crc = *crc;
                            *sig_size = *size;
                        }
                        continue;
                    }
                    let flush = core::mem::take(carry);
                    for flushed in flush {
                        commit_byte(crc, size, *wanted, data, flushed)?;
                    }
                    if byte == DESC_SIG_BYTES[0] {
                        carry.push(byte);
                    } else {
                        commit_byte(crc, size, *wanted, data, byte)?;
                    }
                },
            },
            State::Inflate(entry) => match entry.stage {
                InflateStage::Deflate => match entry.inflater.step(&mut self.reader)? {
                    Step::NeedInput => Ok(Progress::NeedInput),
                    Step::Finished => {
                        entry.inflater.bits_mut().align();
                        let pending = entry.inflater.bits_mut().aligned_len_bytes() as u64;
                        entry.compressed_bytes =
                            self.reader.consumed - entry.entry_read_start - pending;
                        if entry.bit3 {
                            entry.stage = InflateStage::DescFirst;
                            return Ok(Progress::Progress);
                        }
                        if entry.compressed_bytes != entry.compressed_size as u64 {
                            return Err(Error::Format);
                        }
                        entry.inflater.bits_mut().unread_aligned(&mut self.reader);
                        if crc32::finish(entry.inflater.crc) != entry.expected_crc
                            || entry.inflater.size != entry.expected_size
                        {
                            return Err(Error::Format);
                        }
                        if entry.wanted {
                            let name = core::mem::take(&mut entry.name);
                            let data = core::mem::take(&mut entry.inflater.out);
                            self.push_entry(name, data);
                        }
                        *state = State::LocalHeader { buf: Vec::new() };
                        Ok(Progress::Progress)
                    }
                },
                InflateStage::DescFirst => {
                    let Some(value) = entry.inflater.bits_mut().read(&mut self.reader, 32) else {
                        return Ok(Progress::NeedInput);
                    };
                    if value == DATA_DESCRIPTOR_SIG {
                        entry.stage = InflateStage::DescCrc;
                    } else {
                        entry.desc_crc = value;
                        entry.stage = InflateStage::DescCsize;
                    }
                    Ok(Progress::Progress)
                }
                InflateStage::DescCrc => {
                    let Some(value) = entry.inflater.bits_mut().read(&mut self.reader, 32) else {
                        return Ok(Progress::NeedInput);
                    };
                    entry.desc_crc = value;
                    entry.stage = InflateStage::DescCsize;
                    Ok(Progress::Progress)
                }
                InflateStage::DescCsize => {
                    let Some(value) = entry.inflater.bits_mut().read(&mut self.reader, 32) else {
                        return Ok(Progress::NeedInput);
                    };
                    entry.desc_csize = value;
                    entry.stage = InflateStage::DescUsize;
                    Ok(Progress::Progress)
                }
                InflateStage::DescUsize => {
                    let Some(value) = entry.inflater.bits_mut().read(&mut self.reader, 32) else {
                        return Ok(Progress::NeedInput);
                    };
                    if entry.compressed_bytes != entry.desc_csize as u64
                        || entry.inflater.size != value as u64
                        || crc32::finish(entry.inflater.crc) != entry.desc_crc
                    {
                        return Err(Error::Format);
                    }
                    entry.inflater.bits_mut().unread_aligned(&mut self.reader);
                    if entry.wanted {
                        let name = core::mem::take(&mut entry.name);
                        let data = core::mem::take(&mut entry.inflater.out);
                        self.push_entry(name, data);
                    }
                    *state = State::LocalHeader { buf: Vec::new() };
                    Ok(Progress::Progress)
                }
            },
            State::Done => Ok(Progress::Done),
        }
    }
}

/// Folds one payload byte into CRC/size tracking and, for wanted entries,
/// the collected data (enforcing the size cap).
fn commit_byte(
    crc: &mut u32,
    size: &mut u64,
    wanted: bool,
    data: &mut Vec<u8>,
    byte: u8,
) -> Result<(), Error> {
    *crc = crc32::update_byte(*crc, byte);
    *size += 1;
    if wanted {
        if *size > MAX_ENTRY_SIZE {
            return Err(Error::TooLarge);
        }
        data.push(byte);
    }
    Ok(())
}

fn fill_to(buf: &mut Vec<u8>, reader: &mut Reader, need: usize) {
    if buf.len() >= need {
        return;
    }
    let take = core::cmp::min(need - buf.len(), reader.available());
    if take == 0 {
        return;
    }
    if let Some(chunk) = reader.take(take) {
        buf.extend_from_slice(chunk);
    }
}

/// True if the extra-fields chain contains a ZIP64 header (id 0x0001).
fn extra_has_zip64(extra: &[u8]) -> bool {
    let mut offset = 0usize;
    while offset + 4 <= extra.len() {
        let id = u16::from_le_bytes([extra[offset], extra[offset + 1]]);
        let size = u16::from_le_bytes([extra[offset + 2], extra[offset + 3]]) as usize;
        if id == 0x0001 {
            return true;
        }
        offset += 4 + size;
    }
    false
}

/// Basename with directories stripped (both separators) and ASCII-lowercased,
/// so wants match regardless of how the archive spells paths.
fn basename_lower(name: &[u8]) -> Vec<u8> {
    let base = match name.iter().rposition(|&byte| byte == b'/' || byte == b'\\') {
        Some(index) => &name[index + 1..],
        None => name,
    };
    base.iter().map(|byte| byte.to_ascii_lowercase()).collect()
}

fn le16(bytes: &[u8], offset: usize) -> u16 {
    u16::from_le_bytes([bytes[offset], bytes[offset + 1]])
}

fn le32(bytes: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes([
        bytes[offset],
        bytes[offset + 1],
        bytes[offset + 2],
        bytes[offset + 3],
    ])
}

#[cfg(test)]
mod tests {
    use super::*;

    const NORMAL_ZIP_HEX: &str = "504b0304140000000800000021500f4aaa391f0000001d0000000c0000005245\
534f555243452e4d41508b0e4e2e4a4dcd0b4e2c4b2d8ae5e5724a4cce4e2fca\
2fcd4bb135e4e50200504b0304140000000800000021503a0567b35f010000f0\
0800000c0000005245534f555243452e303031f3cacfc8cbab54704e2c2e492c\
4fac54f01ae58ff2e9c86760646266616563e7e0e4e2e6e1e5e3171014121611\
151397909492969195935750545256515553d7d0d4d2d6d1d5d3373034323631\
3533b7b0b4b2b6b1b5b37770747276717573f7f0f4f2f6f1f5f30f080c0a0e09\
0d0b8f888c8a8e898d8b4f484c4a4e494d4bcfc8cccacec9cdcb2f282c2a2e29\
2d2bafa8acaaaea9adab6f686c6a6e696d6befe8eceaeee9edeb9f3071d2e429\
53a74d9f3173d6ec3973e7cd5fb070d1e2254b972d5fb172d5ea356bd7addfb0\
71d3e62d5bb76ddfb173d7ee3d7bf7ed3f70f0d0e123478f1d3f71f2d4e93367\
cf9dbf70f1d2e52b57af5dbf71f3d6ed3b77efdd7ff0f0d1e3274f9f3d7ff1f2\
d5eb376fdfbdfff0f1d3e72f5fbf7dfff1f3d7ef3f7ffffd1ff5ffc8f67f4946\
aa4261696672b64252517e799e425a7e854256696e41b1427e596a9102483a27\
b1aa5221253f9d6b54eda8da51b594a90500504b010214031400000008000000\
21500f4aaa391f0000001d0000000c0000000000000000000000800100000000\
5245534f555243452e4d4150504b01021403140000000800000021503a0567b3\
5f010000f00800000c00000000000000000000008001490000005245534f5552\
43452e303031504b0506000000000200020074000000d20100000000";

    const STREAM_ZIP_HEX: &str = "504b030414000800080000002150000000000000000000000000100000006469\
722f5245534f555243452e4d41508b0e4e2e4a4dcd0b4e2c4b2d8ae5e5724a4c\
ce4e2fca2fcd4bb135e4e50200504b07080f4aaa391f0000001d000000504b03\
04140008000800000021500000000000000000000000000c0000005245534f55\
5243452e303031f3cacfc8cbab54704e2c2e492c4fac54f01ae58ff2e9c86760\
646266616563e7e0e4e2e6e1e5e3171014121611151397909492969195935750\
545256515553d7d0d4d2d6d1d5d33730343236313533b7b0b4b2b6b1b5b37770\
747276717573f7f0f4f2f6f1f5f30f080c0a0e090d0b8f888c8a8e898d8b4f48\
4c4a4e494d4bcfc8cccacec9cdcb2f282c2a2e292d2bafa8acaaaea9adab6f68\
6c6a6e696d6befe8eceaeee9edeb9f3071d2e42953a74d9f3173d6ec3973e7cd\
5fb070d1e2254b972d5fb172d5ea356bd7addfb071d3e62d5bb76ddfb173d7ee\
3d7bf7ed3f70f0d0e123478f1d3f71f2d4e93367cf9dbf70f1d2e52b57af5dbf\
71f3d6ed3b77efdd7ff0f0d1e3274f9f3d7ff1f2d5eb376fdfbdfff0f1d3e72f\
5fbf7dfff1f3d7ef3f7ffffd1ff5ffc8f67f4946aa4261696672b64252517e79\
9e425a7e854256696e41b1427e596a9102483a27b1aa5221253f9d6b54eda8da\
51b594a90500504b07083a0567b35f010000f0080000504b0102140314000800\
0800000021500f4aaa391f0000001d0000001000000000000000000000008001\
000000006469722f5245534f555243452e4d4150504b01021403140008000800\
000021503a0567b35f010000f00800000c000000000000000000000080015d00\
00005245534f555243452e303031504b0506000000000200020078000000f601\
00000000";

    const STORED_DESC_ZIP_HEX: &str =
        "504b030414000800000000000000000000000000000000000000090000004e4f\
4953452e42494e78787878504b0708ffffffffffffffffffffffff7979797950\
4b0708d7d06c2d1800000018000000504b030414000800000000000000000000\
0000000000000000000a00000053544f5245442e54585473746f726564206465\
7363726970746f72207061796c6f6164504b0708ffffffffffffffffffffffff\
7461696c504b07086ac9057a2d0000002d000000504b01020000000000000000\
0000000000000000000000000000000000000000000000000000000000000000\
504b0506000000000000000000000000000000000000";

    const FAKE_BYTES: [u8; 16] = [
        0x50, 0x4b, 0x07, 0x08, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff,
        0xff,
    ];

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

    fn map_data() -> Vec<u8> {
        b"[ScreenSaver]\r\nBackground=1\r\n".to_vec()
    }

    fn data001() -> Vec<u8> {
        let mut out = Vec::new();
        for _ in 0..40 {
            out.extend_from_slice(b"Johnny Castaway ");
        }
        for _ in 0..3 {
            out.extend((0u8..=255).collect::<Vec<_>>());
        }
        for _ in 0..20 {
            out.extend_from_slice(b"the quick brown fox jumps over the lazy dog\n");
        }
        out
    }

    fn feed_chunks(stream: &mut ZipStream, bytes: &[u8], chunk: usize) {
        for piece in bytes.chunks(chunk) {
            stream.feed(piece).unwrap();
            if stream.complete() {
                break;
            }
        }
    }

    #[test]
    fn extracts_normal_zip_without_data_descriptors() {
        let zip = hex(NORMAL_ZIP_HEX);
        let mut stream = ZipStream::new();
        feed_chunks(&mut stream, &zip, 5);
        stream.finish().unwrap();
        assert_eq!(stream.entries().len(), 2);
        assert_eq!(stream.entries()[0].name, b"RESOURCE.MAP");
        assert_eq!(stream.entries()[0].data, map_data());
        assert_eq!(stream.entries()[1].name, b"RESOURCE.001");
        assert_eq!(stream.entries()[1].data, data001());
    }

    #[test]
    fn extracts_wanted_entries_from_streamed_data_descriptor_zip() {
        let zip = hex(STREAM_ZIP_HEX);
        let mut stream = ZipStream::new();
        stream.want(b"resource.map");
        stream.want(b"RESOURCE.001");
        feed_chunks(&mut stream, &zip, 3);
        assert!(stream.complete());
        stream.finish().unwrap();
        assert_eq!(stream.entries().len(), 2);
        assert_eq!(stream.entries()[0].name, b"dir/RESOURCE.MAP");
        assert_eq!(stream.entries()[0].data, map_data());
        assert_eq!(stream.entries()[1].name, b"RESOURCE.001");
        assert_eq!(stream.entries()[1].data, data001());
    }

    #[test]
    fn stops_after_the_last_wanted_entry() {
        let zip = hex(STREAM_ZIP_HEX);
        let mut stream = ZipStream::new();
        stream.want(b"RESOURCE.MAP");
        feed_chunks(&mut stream, &zip, 1);
        assert!(stream.complete());
        stream.finish().unwrap();
        assert_eq!(stream.entries().len(), 1);
        assert_eq!(stream.entries()[0].data, map_data());
    }

    #[test]
    fn extracts_stored_entry() {
        let data = b"stored payload".to_vec();
        let crc = crc32::finish(crc32::update(0xffff_ffff, &data));
        let name = b"STORED.TXT";
        let mut zip = Vec::new();
        zip.extend_from_slice(&LOCAL_HEADER_SIG);
        zip.extend_from_slice(&20u16.to_le_bytes());
        zip.extend_from_slice(&0u16.to_le_bytes());
        zip.extend_from_slice(&0u16.to_le_bytes());
        zip.extend_from_slice(&0u16.to_le_bytes());
        zip.extend_from_slice(&0u16.to_le_bytes());
        zip.extend_from_slice(&crc.to_le_bytes());
        zip.extend_from_slice(&(data.len() as u32).to_le_bytes());
        zip.extend_from_slice(&(data.len() as u32).to_le_bytes());
        zip.extend_from_slice(&(name.len() as u16).to_le_bytes());
        zip.extend_from_slice(&0u16.to_le_bytes());
        zip.extend_from_slice(name);
        zip.extend_from_slice(&data);
        zip.extend_from_slice(&CENTRAL_SIG);

        let mut stream = ZipStream::new();
        feed_chunks(&mut stream, &zip, 2);
        stream.finish().unwrap();
        assert_eq!(stream.entries().len(), 1);
        assert_eq!(stream.entries()[0].name, name);
        assert_eq!(stream.entries()[0].data, data);
    }

    #[test]
    fn missing_wanted_entry_fails_at_finish() {
        let zip = hex(NORMAL_ZIP_HEX);
        let mut stream = ZipStream::new();
        stream.want(b"OTHER.BIN");
        feed_chunks(&mut stream, &zip, 64);
        assert!(stream.complete() == false);
        assert_eq!(stream.finish(), Err(Error::Format));
        assert!(stream.entries().is_empty());
    }

    #[test]
    fn truncated_zip_reports_truncated() {
        let zip = hex(STREAM_ZIP_HEX);
        let mut stream = ZipStream::new();
        stream.feed(&zip[..40]).unwrap();
        assert_eq!(stream.finish(), Err(Error::Truncated));
    }

    #[test]
    fn rejects_unsupported_methods() {
        let mut zip = Vec::new();
        zip.extend_from_slice(&LOCAL_HEADER_SIG);
        zip.extend_from_slice(&20u16.to_le_bytes());
        zip.extend_from_slice(&0u16.to_le_bytes());
        zip.extend_from_slice(&99u16.to_le_bytes());
        zip.extend_from_slice(&[0u8; 8]);
        zip.extend_from_slice(&[0u8; 12]);
        zip.extend_from_slice(&0u16.to_le_bytes());
        zip.extend_from_slice(&0u16.to_le_bytes());
        let mut stream = ZipStream::new();
        assert_eq!(stream.feed(&zip), Err(Error::Unsupported));
    }
    #[test]
    fn scans_past_stored_data_descriptor_entries() {
        let zip = hex(STORED_DESC_ZIP_HEX);
        let mut stream = ZipStream::new();
        stream.want(b"stored.txt");
        feed_chunks(&mut stream, &zip, 1);
        assert!(stream.complete());
        stream.finish().unwrap();
        assert_eq!(stream.entries().len(), 1);
        let mut expected = b"stored descriptor payload".to_vec();
        expected.extend_from_slice(&FAKE_BYTES);
        expected.extend_from_slice(b"tail");
        assert_eq!(stream.entries()[0].data, expected);
    }

    #[test]
    fn extracts_stored_data_descriptor_entries_without_wants() {
        let zip = hex(STORED_DESC_ZIP_HEX);
        let mut stream = ZipStream::new();
        feed_chunks(&mut stream, &zip, 7);
        stream.finish().unwrap();
        assert_eq!(stream.entries().len(), 2);
        assert_eq!(stream.entries()[1].name, b"STORED.TXT");
        assert_eq!(stream.entries()[1].data.len(), 25 + 16 + 4);
    }
}
