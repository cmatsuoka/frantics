use antics_assets::Error as AssetError;

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Error {
    Asset(AssetError),
    NotFound,
    InvalidInput,
    InvalidTables,
    Unsupported,
    OutOfBounds,
    BudgetExceeded,
    PaletteCacheFull,
    SelectionEmpty,
}

impl From<AssetError> for Error {
    fn from(error: AssetError) -> Self {
        Self::Asset(error)
    }
}
