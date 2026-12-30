#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Error {
    Truncated,
    InvalidMagic,
    InvalidFormat,
    Unsupported,
    OutOfRange,
    InvalidName,
    DuplicateId,
    ChecksumMismatch,
    Allocation,
    /// A content-table section is missing or malformed.
    InvalidTables,
}
