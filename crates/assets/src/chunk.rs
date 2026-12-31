//! Tagged chunk framing used inside archive record payloads.

use alloc::vec::Vec;

use crate::Error;

/// High bit of the length word: the chunk's data is itself a chunk stream.
pub const FLAG_CONTAINER: u32 = 0x8000_0000;
/// Low 31 bits of the length word hold the data byte length.
pub const LENGTH_MASK: u32 = 0x7FFF_FFFF;

/// One `tag[4] + u32le(length | container flag) + data` entry.
///
/// Container data is kept raw so a parse/encode round-trip preserves
/// unknown or non-canonical nested chunks byte-for-byte.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Chunk {
    pub tag: [u8; 4],
    pub container: bool,
    pub data: Vec<u8>,
}

impl Chunk {
    pub fn new(tag: [u8; 4], container: bool, data: Vec<u8>) -> Self {
        Self { tag, container, data }
    }

    /// Parse this chunk's data as a nested chunk stream (container chunks only).
    pub fn children(&self) -> Result<Vec<Chunk>, Error> {
        parse(&self.data)
    }
}

/// Splits the leading chunk off `stream`: returns its tag, container
/// flag, payload slice, and the number of bytes consumed. The single
/// framing decoder both the chunk list and the direct readers use.
pub fn split(stream: &[u8]) -> Result<([u8; 4], bool, &[u8], usize), Error> {
    let header = stream.get(..8).ok_or(Error::Truncated)?;
    let mut tag = [0u8; 4];
    tag.copy_from_slice(&header[..4]);
    let raw = u32::from_le_bytes([header[4], header[5], header[6], header[7]]);
    let end = 8usize
        .checked_add((raw & LENGTH_MASK) as usize)
        .ok_or(Error::Truncated)?;
    let data = stream.get(8..end).ok_or(Error::Truncated)?;
    Ok((tag, raw & FLAG_CONTAINER != 0, data, end))
}

/// Parse a flat chunk stream, retaining each chunk's raw payload.
pub fn parse(stream: &[u8]) -> Result<Vec<Chunk>, Error> {
    let mut chunks = Vec::new();
    let mut pos = 0usize;
    while pos < stream.len() {
        let (tag, container, data, used) = split(&stream[pos..])?;
        chunks.push(Chunk {
            tag,
            container,
            data: data.to_vec(),
        });
        pos += used;
    }
    Ok(chunks)
}

/// Encode chunks back to their raw framing; exact inverse of [`parse`].
pub fn encode(chunks: &[Chunk]) -> Vec<u8> {
    let mut out = Vec::new();
    for chunk in chunks {
        out.extend_from_slice(&chunk.tag);
        let mut len = chunk.data.len() as u32 & LENGTH_MASK;
        if chunk.container {
            len |= FLAG_CONTAINER;
        }
        out.extend_from_slice(&len.to_le_bytes());
        out.extend_from_slice(&chunk.data);
    }
    out
}

/// Find the first chunk with `tag` in a parsed chunk list.
pub fn find<'a>(chunks: &'a [Chunk], tag: &[u8; 4]) -> Option<&'a Chunk> {
    chunks.iter().find(|chunk| &chunk.tag == tag)
}

/// Build a leaf chunk (container flag clear).
pub fn leaf(tag: [u8; 4], data: Vec<u8>) -> Chunk {
    Chunk::new(tag, false, data)
}

/// Build a container chunk whose payload is the encoded `children` stream.
pub fn container(tag: [u8; 4], children: &[Chunk]) -> Chunk {
    Chunk::new(tag, true, encode(children))
}
