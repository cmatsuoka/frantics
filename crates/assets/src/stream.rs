use alloc::vec::Vec;

use crate::Error;

pub const CODEC_NONE: u8 = 0;
pub const CODEC_PACKED: u8 = 1;
pub const CODEC_LZW: u8 = 2;

/// Decode one framed record stream (`kind:u8, count:u32le, data...`).
pub fn decode(stream: &[u8]) -> Result<Vec<u8>, Error> {
    if stream.len() < 5 {
        return Err(Error::Truncated);
    }
    let count = u32::from_le_bytes([stream[1], stream[2], stream[3], stream[4]]) as usize;
    let data = &stream[5..];
    match stream[0] {
        CODEC_NONE => {
            if data.len() != count {
                return Err(Error::InvalidFormat);
            }
            Ok(data.to_vec())
        }
        CODEC_PACKED => decode_packed(data, count),
        CODEC_LZW => crate::lzw::decode_stream(stream),
        _ => Err(Error::Unsupported),
    }
}

fn decode_packed(data: &[u8], count: usize) -> Result<Vec<u8>, Error> {
    let mut out = Vec::with_capacity(count.min(1 << 24));
    let mut pos = 0usize;
    while pos < data.len() {
        let head = data[pos];
        pos += 1;
        let len = (head & 0x7F) as usize;
        if head & 0x80 == 0 {
            let end = pos.checked_add(len).ok_or(Error::Truncated)?;
            if end > data.len() {
                return Err(Error::Truncated);
            }
            if out.len().checked_add(len).ok_or(Error::OutOfRange)? > count {
                return Err(Error::InvalidFormat);
            }
            out.extend_from_slice(&data[pos..end]);
            pos = end;
        } else {
            let byte = *data.get(pos).ok_or(Error::Truncated)?;
            pos += 1;
            if out.len().checked_add(len).ok_or(Error::OutOfRange)? > count {
                return Err(Error::InvalidFormat);
            }
            out.resize(out.len() + len, byte);
        }
    }
    if out.len() != count {
        return Err(Error::InvalidFormat);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn framed(kind: u8, count: u32, data: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        out.push(kind);
        out.extend_from_slice(&count.to_le_bytes());
        out.extend_from_slice(data);
        out
    }

    #[test]
    fn packed_stream_decodes_literals_and_runs() {
        let stream = framed(CODEC_PACKED, 9, &[0x03, b'a', b'b', b'c', 0x82, b'x', 0x04, b'd', b'e', b'f', b'g']);
        assert_eq!(decode(&stream).unwrap(), b"abcxxdefg");
    }

    #[test]
    fn none_stream_requires_the_declared_count() {
        assert_eq!(decode(&framed(CODEC_NONE, 3, b"abc")).unwrap(), b"abc");
        assert_eq!(decode(&framed(CODEC_NONE, 4, b"abc")), Err(Error::InvalidFormat));
        assert_eq!(decode(&framed(CODEC_NONE, 2, b"abc")), Err(Error::InvalidFormat));
    }

    #[test]
    fn packed_stream_rejects_count_mismatch_and_truncation() {
        assert_eq!(decode(&framed(CODEC_PACKED, 2, &[0x03, b'a', b'b', b'c'])), Err(Error::InvalidFormat));
        assert_eq!(decode(&framed(CODEC_PACKED, 3, &[0x02, b'a'])), Err(Error::Truncated));
        assert_eq!(decode(&framed(CODEC_PACKED, 3, &[0x82])), Err(Error::Truncated));
        assert_eq!(decode(&framed(CODEC_PACKED, 1, &[0x02, b'a', b'b'])), Err(Error::InvalidFormat));
    }

    #[test]
    fn short_and_unknown_streams_are_rejected() {
        assert_eq!(decode(&[CODEC_NONE]), Err(Error::Truncated));
        assert_eq!(decode(&framed(7, 0, &[])), Err(Error::Unsupported));
    }
}
