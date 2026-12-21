#![allow(dead_code)]

use std::path::PathBuf;

/// The shipped resource pack lives in the workspace `resources/` checkout
/// (never committed; hosts point `ANTICS_CORPUS_DIR` elsewhere, and a CI
/// setup can populate `resources/` from the archive.org distribution).
pub fn corpus_dir() -> PathBuf {
    if let Some(path) = std::env::var_os("ANTICS_CORPUS_DIR") {
        return PathBuf::from(path);
    }
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../resources")
}

pub fn corpus_file(relative: &str) -> PathBuf {
    corpus_dir().join(relative)
}

pub fn read(relative: &str) -> Vec<u8> {
    let path = corpus_file(relative);
    std::fs::read(&path).unwrap_or_else(|error| {
        panic!(
            "failed to read corpus file {}: {error} — populate the resources/ \
             directory from the shipped pack (scrantic-run.zip contains \
             RESOURCE.001, RESOURCE.MAP, SCRANTIC.EXE, SCRANTIC.INI)",
            path.display()
        )
    })
}
