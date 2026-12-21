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
}
