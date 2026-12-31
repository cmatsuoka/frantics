//! Fails when a shipped pack's record names leak into the runtime's
//! production sources — the boundary check for content agnosticism.
//!
//! Every `.rs` file under `crates/runtime/src` is scanned up to its
//! `mod tests` header (test code may reference pack names). Protocol
//! names (`FILES.VIN`, `TABLES.ATBL`) and token-free engine constants
//! (e.g. the EGA-16 fallback bytes) are outside this gate's scope.

use std::fs;
use std::path::Path;

/// Shipped record names and name fragments that must never appear in
/// production code.
const PACK_TOKENS: &[&str] = &[
    "BACKGRND.BMP",
    "CLOUDS.BMP",
    "HOLIDAY.BMP",
    "MJJOG2.BMP",
    "MRAFT",
    "OCEAN",
    "TRUNK.BMP",
    "JOHNCAST",
    "JOHNWALK",
    "NIGHT.SCR",
    "INTRO.SCR",
    "ISLAND2.SCR",
    "ISLETEMP",
    "JOFFICE.SCR",
    "SUZBEACH.SCR",
    "THEEND.SCR",
    "FISHING",
    "JOHNNY",
    "MARY",
    "SUZY",
    "VISITOR",
    "ACTIVITY",
    "BUILDING",
    "MISCGAG",
    "STAND",
    "WALKSTUF",
];

fn is_right_boundary(byte: u8) -> bool {
    // Record names carry digit suffixes (OCEAN00.SCR), so a digit ends a
    // stem match; anything else word-like extends the identifier.
    !is_word_byte(byte) || byte.is_ascii_digit()
}

fn is_word_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_'
}

/// True when `text` carries `token` as a whole record name, so tokens
/// embedded in identifiers (MARY in PRIMARY_KIND, ACTIVITY in
/// WAVE_ACTIVITY_THRESHOLD) don't match.
fn contains_token(text: &str, token: &str) -> bool {
    let haystack = text.as_bytes();
    let needle = token.as_bytes();
    if haystack.len() < needle.len() {
        return false;
    }
    (0..=haystack.len() - needle.len()).any(|start| {
        haystack[start..start + needle.len()] == *needle
            && (start == 0 || !is_word_byte(haystack[start - 1]))
            && (start + needle.len() == haystack.len()
                || is_right_boundary(haystack[start + needle.len()]))
    })
}

#[test]
fn shipped_literals_match_and_identifiers_do_not() {
    assert!(contains_token("OCEAN00.SCR", "OCEAN"));
    assert!(contains_token("NIGHT.SCR", "NIGHT.SCR"));
    assert!(contains_token("load(\"ISLAND2.SCR\")", "ISLAND2.SCR"));
    assert!(!contains_token("PRIMARY_KIND", "MARY"));
    assert!(!contains_token("WAVE_ACTIVITY_THRESHOLD", "ACTIVITY"));
    assert!(!contains_token("understand", "STAND"));
}

fn scan_dir(dir: &Path, violations: &mut Vec<String>) {
    for entry in fs::read_dir(dir).expect("runtime sources are readable") {
        let path = entry.expect("dir entry").path();
        if path.is_dir() {
            scan_dir(&path, violations);
            continue;
        }
        if path.extension().and_then(|ext| ext.to_str()) != Some("rs") {
            continue;
        }
        let text = fs::read_to_string(&path).expect("source is UTF-8");
        let production = match text.find("mod tests {") {
            Some(index) => &text[..index],
            None => text.as_str(),
        };
        for token in PACK_TOKENS {
            if contains_token(production, token) {
                violations.push(format!(
                    "{}: {token}",
                    path.file_name().expect("file name").to_string_lossy()
                ));
            }
        }
    }
}

#[test]
fn production_sources_carry_no_pack_record_names() {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut violations = Vec::new();
    scan_dir(&src, &mut violations);
    assert!(
        violations.is_empty(),
        "pack names leaked into production sources: {violations:?}"
    );
}
