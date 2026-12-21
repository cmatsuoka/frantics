pub type Rgb = [u8; 3];
pub type Palette = [Rgb; PALETTE_ENTRIES];

pub const PALETTE_ENTRIES: usize = 16;
pub const ZERO: Palette = [[0, 0, 0]; PALETTE_ENTRIES];
