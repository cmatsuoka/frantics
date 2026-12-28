//! Failure modes of the setup crate's parsers.

/// Why a parse or extraction step failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    /// Malformed input: bad signature, failed checksum, or inconsistent fields.
    Format,
    /// Well-formed but intentionally not handled (e.g. encryption, ZIP64).
    Unsupported,
    /// An entry grew past the size cap while being decompressed.
    TooLarge,
    /// Input ended before the stream could complete.
    Truncated,
}
