pub const MAGIC: [u8; 4] = *b"ATBL";
pub const VERSION: u16 = 1;
pub const HEADER_LEN: usize = 8;
pub const SECTION_HEADER_LEN: usize = 8;

pub const TAG_TRANSITION_MATRIX: [u8; 4] = *b"TRAN";
pub const TAG_OPTION_LISTS: [u8; 4] = *b"OPTL";
pub const TAG_WIPE_PARAMS: [u8; 4] = *b"WPAR";
pub const TAG_WIPE_ROWS: [u8; 4] = *b"WROW";
pub const TAG_SCENE_WIPE_IDS: [u8; 4] = *b"SWID";
pub const TAG_RECIPE_POOL: [u8; 4] = *b"RECP";
pub const TAG_ADS_REGISTRY: [u8; 4] = *b"ADSR";
pub const TAG_HOLIDAY_RECTS: [u8; 4] = *b"HOLR";
pub const TAG_BACKGROUND_MOVIES: [u8; 4] = *b"BMOV";
pub const TAG_WAVE_FRAME_TRACKS: [u8; 4] = *b"WFRM";
pub const TAG_DEFAULT_PALETTE: [u8; 4] = *b"DPAL";
pub const TAG_GRAY_RAMP: [u8; 4] = *b"GRAM";

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct Tables;
