//! `FILES.VIN` — the asset load manifest stored as a regular archive
//! record: a CRLF-terminated list of lowercase filename patterns with `*`
//! wildcards. Raw text payload, never a chunk stream.

use alloc::vec::Vec;

use crate::Error;

/// Parse the manifest payload into pattern lines. Every line (including
/// the last) must be CRLF-terminated; lines are lowercase `*` wildcard
/// basename patterns (no leading separator characters).
pub fn parse(payload: &[u8]) -> Result<Vec<Vec<u8>>, Error> {
    let mut lines = Vec::new();
    let mut pos = 0usize;
    while pos < payload.len() {
        let Some(carriage) = payload[pos..].iter().position(|&b| b == b'\r').map(|i| pos + i) else {
            return Err(Error::InvalidFormat);
        };
        let Some(line_feed) = payload[pos..].iter().position(|&b| b == b'\n').map(|i| pos + i) else {
            return Err(Error::InvalidFormat);
        };
        if carriage + 1 != line_feed {
            return Err(Error::InvalidFormat);
        }
        validate_pattern(&payload[pos..carriage])?;
        lines.push(payload[pos..carriage].to_vec());
        pos = line_feed + 1;
    }
    Ok(lines)
}

/// Match a lowercased record name against a manifest pattern (`*`
/// wildcards anywhere in the pattern).
pub fn matches(pattern: &[u8], name: &[u8]) -> bool {
    pattern.eq_ignore_ascii_case(name)
        || wildcard_match(pattern, 0, name, 0)
}

fn wildcard_match(pattern: &[u8], mut p: usize, name: &[u8], mut n: usize) -> bool {
    while p < pattern.len() {
        match pattern[p] {
            b'*' => {
                // Collapse consecutive stars; try every suffix position.
                while p < pattern.len() && pattern[p] == b'*' {
                    p += 1;
                }
                if p == pattern.len() {
                    return true;
                }
                for next in n..=name.len() {
                    if wildcard_match(pattern, p, name, next) {
                        return true;
                    }
                }
                return false;
            }
            b'?' => {
                if n >= name.len() {
                    return false;
                }
                p += 1;
                n += 1;
            }
            byte => {
                if n >= name.len() || name[n].to_ascii_lowercase() != byte.to_ascii_lowercase() {
                    return false;
                }
                p += 1;
                n += 1;
            }
        }
    }
    n == name.len()
}

fn validate_pattern(line: &[u8]) -> Result<(), Error> {
    if line.is_empty() {
        return Err(Error::InvalidFormat);
    }
    for &byte in line {
        if byte == b'*'
            || byte == b'?'
            || byte == b'.'
            || (byte.is_ascii_lowercase() || byte.is_ascii_digit())
        {
            continue;
        }
        return Err(Error::InvalidFormat);
    }
    Ok(())
}
