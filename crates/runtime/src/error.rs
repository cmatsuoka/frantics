//! Failure modes of runtime execution. Byte-stream parsing problems bubble up
//! from the asset layer as [`Error::Asset`]; the remaining variants describe
//! conditions detected while running scripts, tables, or compositing frames.

use antics_assets::Error as AssetError;

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Error {
    /// A byte stream failed to parse or validate in the asset layer.
    Asset(AssetError),
    /// A named record or resource is absent from the pack.
    NotFound,
    /// Script or scene data does not match what the spec allows.
    InvalidInput,
    /// A content-table section is missing or malformed.
    InvalidTables,
    /// A well-formed request the engine intentionally does not implement.
    Unsupported,
    /// A coordinate or index lies outside the drawable area.
    OutOfBounds,
    /// A per-frame draw budget (e.g. blit count) has been exhausted.
    BudgetExceeded,
    /// The palette-animation cache has no free slot.
    PaletteCacheFull,
    /// A weighted or playlist selection had no eligible candidates.
    SelectionEmpty,
}

impl From<AssetError> for Error {
    fn from(error: AssetError) -> Self {
        match error {
            AssetError::InvalidTables => Self::InvalidTables,
            other => Self::Asset(other),
        }
    }
}
