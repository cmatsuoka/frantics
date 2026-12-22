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

/// Integer fields keep full `i32` parse results instead of the narrower
/// `u8`/`u16` widths the format ultimately stores; consumers truncate on
/// assignment, matching the original behavior.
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

/// Parse INI text following Windows profile-file semantics: keys match
/// case-insensitively, blanks around `=` are stripped, a `;` only starts a
/// comment at the beginning of a line, the first occurrence of a key wins,
/// and unparseable lines inside the section are ignored. Keys inside other
/// sections are ignored; comment lines and blank lines are skipped.
pub fn parse(text: &[u8]) -> Result<Ini, Error> {
    let mut ini = Ini::default();
    let mut in_section = false;
    let lines = Lines { text, pos: 0 };
    for line in lines {
        let line = trim_blanks(line);
        if line.is_empty() || line[0] == b';' {
            continue;
        }
        if line[0] == b'[' {
            // The section name runs up to the first ']'; trailing content
            // after it is ignored.
            in_section = match line.iter().position(|&b| b == b']') {
                Some(end) => {
                    trim_blanks(&line[1..end]).eq_ignore_ascii_case(b"ScreenSaver.ScreenAntics")
                }
                None => false,
            };
            continue;
        }
        if !in_section {
            continue;
        }
        let Some(key_end) = line.iter().position(|&b| b == b'=') else {
            continue;
        };
        let key = trim_blanks(&line[..key_end]);
        let value = trim_blanks(&line[key_end + 1..]);
        // First occurrence wins: each field is only assigned while still None.
        if ini.source_dir.is_none() && key.eq_ignore_ascii_case(b"SourceDir") {
            ini.source_dir = Some(copy_string(value, SOURCE_DIR_MAX));
        } else if ini.background.is_none() && key.eq_ignore_ascii_case(b"Background") {
            ini.background = Some(parse_int(value));
        } else if ini.clouds.is_none() && key.eq_ignore_ascii_case(b"Clouds") {
            ini.clouds = Some(parse_int(value));
        } else if ini.waves.is_none() && key.eq_ignore_ascii_case(b"Waves") {
            ini.waves = Some(parse_int(value));
        } else if ini.sounds.is_none() && key.eq_ignore_ascii_case(b"Sounds") {
            ini.sounds = Some(parse_int(value));
        } else if ini.password.is_none() && key.eq_ignore_ascii_case(b"Password") {
            ini.password = Some(copy_string(value, PASSWORD_MAX));
        } else if ini.num_days.is_none() && key.eq_ignore_ascii_case(b"NumDays") {
            ini.num_days = Some(parse_int(value));
        } else if ini.introduction.is_none() && key.eq_ignore_ascii_case(b"Introduction") {
            ini.introduction = Some(parse_int(value));
        } else if ini.current_year.is_none() && key.eq_ignore_ascii_case(b"CurrentYear") {
            ini.current_year = Some(parse_int(value));
        } else if ini.current_month.is_none() && key.eq_ignore_ascii_case(b"CurrentMonth") {
            ini.current_month = Some(parse_int(value));
        } else if ini.current_day.is_none() && key.eq_ignore_ascii_case(b"CurrentDay") {
            ini.current_day = Some(parse_int(value));
        } else if ini.start_time.is_none() && key.eq_ignore_ascii_case(b"StartTime") {
            ini.start_time = Some(parse_int(value));
        }
    }
    Ok(ini)
}

/// Yields lines separated by `b'\n'`, stripping one trailing `b'\r'` from
/// every line; a final line without `'\n'` is yielded while bytes remain.
struct Lines<'a> {
    text: &'a [u8],
    pos: usize,
}

impl<'a> Iterator for Lines<'a> {
    type Item = &'a [u8];

    fn next(&mut self) -> Option<Self::Item> {
        let start = self.pos;
        if start >= self.text.len() {
            return None;
        }
        let end = match self.text[start..].iter().position(|&b| b == b'\n') {
            Some(offset) => {
                self.pos = start + offset + 1;
                start + offset
            }
            None => {
                self.pos = self.text.len();
                self.text.len()
            }
        };
        // The guard keeps empty lines (`end == start`) from indexing before
        // the line, which would underflow at position 0.
        Some(if end > start && self.text[end - 1] == b'\r' {
            &self.text[start..end - 1]
        } else {
            &self.text[start..end]
        })
    }
}

/// Strip spaces and tabs from both ends. A `;` inside the slice is literal;
/// comment lines are detected by the caller after leading blanks.
fn trim_blanks(line: &[u8]) -> &[u8] {
    let mut line = line;
    while let Some((&first, rest)) = line.split_first() {
        if first == b' ' || first == b'\t' {
            line = rest;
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
