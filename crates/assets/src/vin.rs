//! `FILES.VIN` — the asset load manifest stored as a regular archive
//! record: a CRLF-terminated list of lowercase filename patterns with `*`
//! wildcards. Raw text payload, never a chunk stream.

use alloc::vec::Vec;

use crate::Error;

/// Manifest roles in the shipped line order: intro scene, session
/// palette, wipe-objects bitmap, day backdrop pattern, night backdrop
/// pattern, shared bitmap, clouds bitmap, sprite-overlay bitmap, gag pack
/// pattern. An optional tenth line names the day-overlay bitmap (the shore-foam
/// band in the shipped pack).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Manifest {
    pub intro: Vec<u8>,
    pub palette: Vec<u8>,
    pub walk_objects: Vec<u8>,
    pub day: Vec<u8>,
    pub night: Vec<u8>,
    pub shared: Vec<u8>,
    pub clouds: Vec<u8>,
    pub sprite_overlay: Vec<u8>,
    pub gag: Vec<u8>,
    pub day_overlay: Option<Vec<u8>>,
}

/// Parse the manifest payload into positional roles. A payload with fewer
/// than nine lines or more than ten is [`Error::InvalidFormat`].
pub fn manifest(payload: &[u8]) -> Result<Manifest, Error> {
    let mut lines = parse(payload)?;
    if lines.len() < 9 || lines.len() > 10 {
        return Err(Error::InvalidFormat);
    }
    let day_overlay = if lines.len() == 10 {
        Some(lines[9].clone())
    } else {
        None
    };
    lines.truncate(9);
    let mut rest = lines.into_iter();
    let mut next = || rest.next().ok_or(Error::InvalidFormat);
    Ok(Manifest {
        intro: next()?,
        palette: next()?,
        walk_objects: next()?,
        day: next()?,
        night: next()?,
        shared: next()?,
        clouds: next()?,
        sprite_overlay: next()?,
        gag: next()?,
        day_overlay,
    })
}

/// Parse the manifest payload into pattern lines. Every line (including
/// the last) must be CRLF-terminated and non-empty, holding a lowercase
/// ASCII filename pattern without CR/LF.
///
/// An empty payload is invalid. Bytes that run out before a CRLF yield
/// [`Error::Truncated`]; a bare LF or a CR not followed by LF yields
/// [`Error::InvalidFormat`].
pub fn parse(payload: &[u8]) -> Result<Vec<Vec<u8>>, Error> {
    if payload.is_empty() {
        return Err(Error::InvalidFormat);
    }
    let mut lines = Vec::new();
    let mut pos = 0usize;
    while pos < payload.len() {
        let rest = &payload[pos..];
        let carriage = rest.iter().position(|&b| b == b'\r');
        let line_feed = rest.iter().position(|&b| b == b'\n');
        let carriage = match (carriage, line_feed) {
            (Some(carriage), Some(line_feed)) if line_feed < carriage => {
                return Err(Error::InvalidFormat);
            }
            (Some(carriage), _) => pos + carriage,
            (None, Some(_)) => return Err(Error::InvalidFormat),
            (None, None) => return Err(Error::Truncated),
        };
        match payload.get(carriage + 1) {
            Some(b'\n') => {}
            Some(_) => return Err(Error::InvalidFormat),
            None => return Err(Error::Truncated),
        }
        validate_pattern(&payload[pos..carriage])?;
        lines.push(payload[pos..carriage].to_vec());
        pos = carriage + 2;
    }
    Ok(lines)
}

/// Match a record name against a manifest pattern. `*` matches any run of
/// bytes and `?` any single byte; literal bytes compare case-insensitively.
pub fn matches(pattern: &[u8], name: &[u8]) -> bool {
    wildcard_match(pattern, name)
}

fn wildcard_match(pattern: &[u8], name: &[u8]) -> bool {
    let mut p = 0usize;
    let mut n = 0usize;
    let mut star: Option<usize> = None;
    let mut mark = 0usize;
    while n < name.len() {
        if p < pattern.len() && pattern[p] == b'*' {
            star = Some(p);
            mark = n;
            p += 1;
        } else if p < pattern.len()
            && (pattern[p] == b'?' || pattern[p].eq_ignore_ascii_case(&name[n]))
        {
            p += 1;
            n += 1;
        } else if let Some(star) = star {
            p = star + 1;
            mark += 1;
            n = mark;
        } else {
            return false;
        }
    }
    while p < pattern.len() && pattern[p] == b'*' {
        p += 1;
    }
    p == pattern.len()
}

fn validate_pattern(line: &[u8]) -> Result<(), Error> {
    if line.is_empty() {
        return Err(Error::InvalidFormat);
    }
    for &byte in line {
        let printable = byte == b' ' || byte.is_ascii_graphic();
        if !printable || byte.is_ascii_uppercase() {
            return Err(Error::InvalidFormat);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_multiple_lines() {
        assert_eq!(
            parse(b"intro.scr\r\nocean*.scr\r\n"),
            Ok(vec![b"intro.scr".to_vec(), b"ocean*.scr".to_vec()])
        );
        assert_eq!(parse(b"*.ads\r\n"), Ok(vec![b"*.ads".to_vec()]));
    }

    #[test]
    fn accepts_underscore_and_dash() {
        assert_eq!(parse(b"mj_amb.bmp\r\n"), Ok(vec![b"mj_amb.bmp".to_vec()]));
        assert_eq!(parse(b"a-b.c\r\n"), Ok(vec![b"a-b.c".to_vec()]));
    }

    #[test]
    fn empty_payload_is_invalid() {
        assert_eq!(parse(b""), Err(Error::InvalidFormat));
    }

    #[test]
    fn empty_line_is_invalid() {
        assert_eq!(parse(b"\r\n"), Err(Error::InvalidFormat));
        assert_eq!(parse(b"abc\r\n\r\n"), Err(Error::InvalidFormat));
    }

    #[test]
    fn uppercase_is_invalid() {
        assert_eq!(parse(b"ABC.bmp\r\n"), Err(Error::InvalidFormat));
        assert_eq!(parse(b"abc.BMP\r\n"), Err(Error::InvalidFormat));
    }

    #[test]
    fn non_printable_is_invalid() {
        assert_eq!(parse(b"abc\x01\r\n"), Err(Error::InvalidFormat));
        assert_eq!(parse(b"abc\x7f\r\n"), Err(Error::InvalidFormat));
        assert_eq!(parse(b"abc\xff\r\n"), Err(Error::InvalidFormat));
    }

    #[test]
    fn bare_lf_is_invalid() {
        assert_eq!(parse(b"abc\n"), Err(Error::InvalidFormat));
        assert_eq!(parse(b"abc\ndef\r\n"), Err(Error::InvalidFormat));
    }

    #[test]
    fn cr_not_followed_by_lf_is_invalid() {
        assert_eq!(parse(b"abc\r\r\n"), Err(Error::InvalidFormat));
        assert_eq!(parse(b"abc\rx\r\n"), Err(Error::InvalidFormat));
    }

    #[test]
    fn missing_crlf_is_truncated() {
        assert_eq!(parse(b"abc"), Err(Error::Truncated));
        assert_eq!(parse(b"abc\r"), Err(Error::Truncated));
        assert_eq!(parse(b"abc\r\nxy"), Err(Error::Truncated));
    }

    #[test]
    fn star_matches_any_run() {
        assert!(matches(b"*.ads", b"fishing.ads"));
        assert!(matches(b"ocean*.scr", b"ocean02.scr"));
        assert!(matches(b"*", b""));
        assert!(matches(b"*", b"anything"));
        assert!(matches(b"a*b*c", b"axxbyyc"));
        assert!(matches(b"**", b"abc"));
    }

    #[test]
    fn question_matches_one_byte() {
        assert!(matches(b"?", b"a"));
        assert!(!matches(b"?", b"ab"));
        assert!(!matches(b"?", b""));
        assert!(matches(b"a?c", b"abc"));
    }

    #[test]
    fn empty_pattern_and_name() {
        assert!(matches(b"", b""));
        assert!(!matches(b"", b"a"));
        assert!(!matches(b"a", b""));
        assert!(matches(b"*", b""));
    }

    #[test]
    fn non_match() {
        assert!(!matches(b"abc", b"abd"));
        assert!(!matches(b"abc", b"abcd"));
        assert!(!matches(b"a*c", b"ab"));
    }

    #[test]
    fn matching_is_case_insensitive() {
        assert!(matches(b"intro.scr", b"INTRO.SCR"));
        assert!(matches(b"OCEAN*.SCR", b"ocean02.scr"));
        assert!(matches(b"*.ads", b"Fishing.Ads"));
    }

    #[test]
    fn manifest_maps_the_shipped_line_order() {
        let payload = b"intro.scr\r\njohncast.pal\r\njohnwalk.bmp\r\nocean*.scr\r\nnight*.scr\r\nbackgrnd.bmp\r\nclouds.bmp\r\nholiday.bmp\r\n*.ads\r\n";
        let parsed = manifest(payload).unwrap();
        assert_eq!(parsed.intro, b"intro.scr");
        assert_eq!(parsed.palette, b"johncast.pal");
        assert_eq!(parsed.walk_objects, b"johnwalk.bmp");
        assert_eq!(parsed.day, b"ocean*.scr");
        assert_eq!(parsed.night, b"night*.scr");
        assert_eq!(parsed.shared, b"backgrnd.bmp");
        assert_eq!(parsed.clouds, b"clouds.bmp");
        assert_eq!(parsed.sprite_overlay, b"holiday.bmp");
        assert_eq!(parsed.gag, b"*.ads");
        assert_eq!(parsed.day_overlay, None);
    }

    #[test]
    fn manifest_accepts_an_optional_day_overlay_line() {
        let payload = b"intro.scr\r\njohncast.pal\r\njohnwalk.bmp\r\nocean*.scr\r\nnight*.scr\r\nbackgrnd.bmp\r\nclouds.bmp\r\nholiday.bmp\r\n*.ads\r\nmraft.bmp\r\n";
        let parsed = manifest(payload).unwrap();
        assert_eq!(parsed.day_overlay, Some(b"mraft.bmp".to_vec()));
    }

    #[test]
    fn manifest_rejects_short_or_overlong_payloads() {
        assert_eq!(
            manifest(b"intro.scr\r\njohncast.pal\r\n"),
            Err(Error::InvalidFormat)
        );
        let overlong = b"intro.scr\r\njohncast.pal\r\njohnwalk.bmp\r\nocean*.scr\r\nnight*.scr\r\nbackgrnd.bmp\r\nclouds.bmp\r\nholiday.bmp\r\n*.ads\r\nmraft.bmp\r\nextra.bmp\r\n";
        assert_eq!(manifest(overlong), Err(Error::InvalidFormat));
        assert_eq!(manifest(b"abc"), Err(Error::Truncated));
    }
}
