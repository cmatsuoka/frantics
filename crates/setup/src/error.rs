#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    Format,
    Unsupported,
    TooLarge,
    Truncated,
}
