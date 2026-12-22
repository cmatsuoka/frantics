//! `SCRANTIC.INI` — settings file with Windows profile-file semantics.
//!
//! Single `[ScreenSaver.ScreenAntics]` section; integer keys parse as
//! decimal strings with an optional sign; string values truncate to their
//! fixed buffer (including the implied NUL). A missing key leaves the
//! caller's default in place, expressed by `Option` fields. Reading only:
//! the writer side ships with the editor support.

use alloc::vec::Vec;

use crate::Error;

/// Maximum lengths per string key, NUL included.
pub const SOURCE_DIR_MAX: usize = 80;
pub const PASSWORD_MAX: usize = 40;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Ini {
    pub source_dir: Option<Vec<u8>>,
    pub background: Option<i32>,
    pub clouds: Option<i32>,
    pub waves: Option<i32>,
    pub sounds: Option<i32>,
    pub password: Option<Vec<u8>>,
    pub num_days: Option<i32>,
    pub introduction: Option<i32>,
    pub current_year: Option<i32>,
    pub current_month: Option<i32>,
    pub current_day: Option<i32>,
    pub start_time: Option<i32>,
}

/// Parse INI text. Keys inside other sections are ignored; whole-line
/// `;` comments and blank lines are skipped; keys are matched exactly
/// (the reader's key set is fixed and cased).
pub fn parse(text: &[u8]) -> Result<Ini, Error> {
    let mut ini = Ini::default();
    let mut in_section = false;
    for line in split_lines(text) {
        let line = trim_ascii(line);
        if line.is_empty() {
            continue;
        }
        if line[0] == b'[' {
            in_section = trim_ascii(&line[1..])
                .strip_suffix(b"]")
                .map(|name| name.eq_ignore_ascii_case(b"ScreenSaver.ScreenAntics"))
                .unwrap_or(false);
            continue;
        }
        if !in_section {
            continue;
        }
        let Some(key_end) = line.iter().position(|&b| b == b'=') else {
            return Err(Error::InvalidFormat);
        };
        let key = &line[..key_end];
        // Profile-file semantics: value blanks are stripped before use.
        let value = trim_ascii(&line[key_end + 1..]);
        match key {
            b"SourceDir" => ini.source_dir = Some(copy_string(value, SOURCE_DIR_MAX)),
            b"Background" => ini.background = Some(parse_int(value)),
            b"Clouds" => ini.clouds = Some(parse_int(value)),
            b"Waves" => ini.waves = Some(parse_int(value)),
            b"Sounds" => ini.sounds = Some(parse_int(value)),
            b"Password" => ini.password = Some(copy_string(value, PASSWORD_MAX)),
            b"NumDays" => ini.num_days = Some(parse_int(value)),
            b"Introduction" => ini.introduction = Some(parse_int(value)),
            b"CurrentYear" => ini.current_year = Some(parse_int(value)),
            b"CurrentMonth" => ini.current_month = Some(parse_int(value)),
            b"CurrentDay" => ini.current_day = Some(parse_int(value)),
            b"StartTime" => ini.start_time = Some(parse_int(value)),
            _ => {}
        }
    }
    Ok(ini)
}

fn split_lines(text: &[u8]) -> Vec<&[u8]> {
    let mut lines = Vec::new();
    let mut start = 0usize;
    for (end, &b) in text.iter().enumerate() {
        if b == b'\n' {
            lines.push(line_end(text, start, end));
            start = end + 1;
        }
    }
    if start < text.len() {
        lines.push(line_end(text, start, text.len()));
    }
    lines
}

fn line_end(text: &[u8], start: usize, end: usize) -> &[u8] {
    if end > start && text[end - 1] == b'\r' {
        &text[start..end - 1]
    } else {
        &text[start..end]
    }
}

/// Strip blanks; a leading `;` comment line collapses to empty.
fn trim_ascii(line: &[u8]) -> &[u8] {
    let mut line = line;
    while let Some((&first, rest)) = line.split_first() {
        if first == b' ' || first == b'\t' {
            line = rest;
        } else if first == b';' {
            return &[];
        } else {
            break;
        }
    }
    while let Some((&last, rest)) = line.split_last() {
        if last == b' ' || last == b'\t' {
            line = rest;
        } else {
            break;
        }
    }
    line
}

/// Copies at most `max - 1` bytes verbatim, mirroring the C reader's fixed
/// ANSI buffer; raw bytes are kept even when they are not valid UTF-8.
fn copy_string(value: &[u8], max: usize) -> Vec<u8> {
    value[..max.saturating_sub(1).min(value.len())].to_vec()
}

/// Optional sign, decimal digits until the first non-digit, saturating.
fn parse_int(value: &[u8]) -> i32 {
    let negative = matches!(value.first(), Some(b'-'));
    let digits = value
        .iter()
        .skip(usize::from(negative || matches!(value.first(), Some(b'+'))));
    let mut result: i32 = 0;
    for &b in digits {
        if !b.is_ascii_digit() {
            break;
        }
        let digit = (b - b'0') as i32;
        // Sign folds into the accumulator so "-2147483648" reaches i32::MIN.
        result = if negative {
            result.saturating_mul(10).saturating_sub(digit)
        } else {
            result.saturating_mul(10).saturating_add(digit)
        };
    }
    result
}
