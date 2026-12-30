//! Palette handling: the 16-entry session palette, its default colors, and a
//! small cache of animated palettes addressed by handle. Scripts load and
//! activate cached palettes; the framebuffer always reads the working copy.

use alloc::vec::Vec;

pub type Rgb = [u8; 3];
pub type Palette = [Rgb; PALETTE_ENTRIES];

pub const PALETTE_ENTRIES: usize = 16;
pub const ZERO: Palette = [[0, 0, 0]; PALETTE_ENTRIES];
/// The spec's palette table has 10 slots: slot 0 is the working copy, these
/// 9 are the handle cache.
pub const CACHE_SLOTS: usize = 9;

/// Shipped default colors, matching the default palette table.
pub const DEFAULT_PALETTE: Palette = [
    [0, 0, 0],
    [0, 0, 128],
    [0, 128, 0],
    [0, 128, 128],
    [128, 0, 0],
    [128, 0, 128],
    [128, 64, 0],
    [192, 192, 192],
    [128, 128, 128],
    [0, 0, 255],
    [0, 255, 0],
    [0, 255, 255],
    [255, 0, 0],
    [255, 0, 255],
    [255, 255, 0],
    [255, 255, 255],
];

/// Shipped default gray ramp: 64 shade bytes from 0x00 up to 0xff.
pub const DEFAULT_GRAY_RAMP: [u8; 64] = [
    0x00, 0x04, 0x08, 0x0c, 0x10, 0x14, 0x18, 0x1c, 0x20, 0x24, 0x28, 0x2c, 0x30, 0x34, 0x38, 0x3c,
    0x40, 0x44, 0x48, 0x4c, 0x50, 0x54, 0x58, 0x5c, 0x60, 0x64, 0x68, 0x6c, 0x70, 0x74, 0x78, 0x7c,
    0x80, 0x84, 0x88, 0x8c, 0x90, 0x94, 0x98, 0x9c, 0xa0, 0xa4, 0xa8, 0xac, 0xb0, 0xb4, 0xb8, 0xbc,
    0xc0, 0xc4, 0xc8, 0xcc, 0xd0, 0xd4, 0xd8, 0xdc, 0xe0, 0xe4, 0xe8, 0xec, 0xf0, 0xf4, 0xf8, 0xff,
];

/// Encodes the default palette section: 16 RGB triplets.
pub(crate) fn encode_default_palette(palette: &Palette) -> Vec<u8> {
    let mut out = Vec::with_capacity(PALETTE_ENTRIES * 3);
    for color in palette {
        out.extend_from_slice(color);
    }
    out
}

/// Encodes the gray ramp section: 64 shade bytes.
pub(crate) fn encode_gray_ramp() -> Vec<u8> {
    DEFAULT_GRAY_RAMP.to_vec()
}

/// Handle-addressed palette cache plus the working copy renderers read from.
/// Activating a handle copies its colors into `working`; releasing a handle
/// frees its slot but leaves the working copy (and rendering) untouched.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PaletteCache {
    working: Palette,
    active: Option<u32>,
    slots: [Option<(u32, Palette)>; CACHE_SLOTS],
}

impl Default for PaletteCache {
    fn default() -> Self {
        Self {
            working: DEFAULT_PALETTE,
            active: None,
            slots: [None; CACHE_SLOTS],
        }
    }
}

impl PaletteCache {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn working(&self) -> &Palette {
        &self.working
    }

    pub fn active_handle(&self) -> Option<u32> {
        self.active
    }

    /// Loads `colors` under `handle`. An existing handle's colors are replaced
    /// in place without consuming a slot; handles are unique per loaded
    /// palette, so a fresh handle needs a free slot or `PaletteCacheFull` is
    /// returned.
    pub fn load(&mut self, handle: u32, colors: Palette) -> Result<(), crate::error::Error> {
        if let Some(slot) = self
            .slots
            .iter_mut()
            .find(|entry| matches!(entry, Some((id, _)) if *id == handle))
        {
            *slot = Some((handle, colors));
            return Ok(());
        }
        let slot = self
            .slots
            .iter_mut()
            .find(|entry| entry.is_none())
            .ok_or(crate::error::Error::PaletteCacheFull)?;
        *slot = Some((handle, colors));
        Ok(())
    }

    pub fn activate(&mut self, handle: u32) -> bool {
        let Some((_, colors)) = self
            .slots
            .iter()
            .find(|entry| matches!(entry, Some((id, _)) if *id == handle))
            .copied()
            .flatten()
        else {
            return false;
        };
        self.working = colors;
        self.active = Some(handle);
        true
    }

    pub fn release(&mut self, handle: u32) -> bool {
        for slot in &mut self.slots {
            if matches!(slot, Some((id, _)) if *id == handle) {
                *slot = None;
                if self.active == Some(handle) {
                    self.active = None;
                }
                return true;
            }
        }
        false
    }

    /// Returns the working-copy color at `index`. Only the shipped 16-entry
    /// session palette is representable: reads wrap modulo 16 and no
    /// 256-entry mode exists yet.
    pub fn color(&self, index: u8) -> Rgb {
        self.working[index as usize % PALETTE_ENTRIES]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ramp(value: u8) -> Palette {
        [[value, value, value]; PALETTE_ENTRIES]
    }

    #[test]
    fn cache_fills_nine_slots_and_reports_full() {
        let mut cache = PaletteCache::new();
        for handle in 1..=CACHE_SLOTS as u32 {
            cache.load(handle, ramp(handle as u8)).unwrap();
        }
        assert_eq!(
            cache.load(99, ramp(0)),
            Err(crate::error::Error::PaletteCacheFull)
        );
    }

    #[test]
    fn duplicate_handle_replaces_colors_without_consuming_a_slot() {
        let mut cache = PaletteCache::new();
        for _ in 0..20 {
            cache.load(1, ramp(9)).unwrap();
        }
        for handle in 2..=CACHE_SLOTS as u32 {
            cache.load(handle, ramp(handle as u8)).unwrap();
        }
        assert_eq!(
            cache.load(99, ramp(0)),
            Err(crate::error::Error::PaletteCacheFull)
        );
        assert!(cache.activate(1));
        assert_eq!(cache.working()[0], [9, 9, 9]);
    }

    #[test]
    fn failed_load_when_full_leaves_existing_slots_untouched() {
        let mut cache = PaletteCache::new();
        for handle in 1..=CACHE_SLOTS as u32 {
            cache.load(handle, ramp(handle as u8)).unwrap();
        }
        assert_eq!(
            cache.load(99, ramp(0)),
            Err(crate::error::Error::PaletteCacheFull)
        );
        for handle in 1..=CACHE_SLOTS as u32 {
            assert!(cache.activate(handle));
            let value = handle as u8;
            assert_eq!(cache.working()[0], [value, value, value]);
        }
    }

    #[test]
    fn activate_copies_to_the_working_palette() {
        let mut cache = PaletteCache::new();
        cache.load(7, ramp(7)).unwrap();
        assert!(cache.activate(7));
        assert_eq!(cache.working()[0], [7, 7, 7]);
        assert_eq!(cache.active_handle(), Some(7));
    }

    #[test]
    fn activate_after_release_fails_and_keeps_the_working_copy() {
        let mut cache = PaletteCache::new();
        cache.load(3, ramp(3)).unwrap();
        assert!(cache.activate(3));
        assert!(cache.release(3));
        assert!(!cache.activate(3));
        assert_eq!(cache.working()[0], [3, 3, 3]);
        assert_eq!(cache.active_handle(), None);
    }

    #[test]
    fn release_frees_a_slot_for_a_new_load() {
        let mut cache = PaletteCache::new();
        for handle in 1..=CACHE_SLOTS as u32 {
            cache.load(handle, ramp(handle as u8)).unwrap();
        }
        assert!(cache.release(4));
        cache.load(10, ramp(10)).unwrap();
        assert_eq!(
            cache.load(11, ramp(11)),
            Err(crate::error::Error::PaletteCacheFull)
        );
        assert!(cache.activate(10));
        assert_eq!(cache.working()[0], [10, 10, 10]);
    }

    #[test]
    fn release_keeps_the_working_copy_and_unknown_activate_is_a_no_op() {
        let mut cache = PaletteCache::new();
        cache.load(3, ramp(3)).unwrap();
        cache.activate(3);
        assert!(!cache.activate(4));
        assert!(cache.release(3));
        assert_eq!(cache.working()[0], [3, 3, 3]);
        assert_eq!(cache.active_handle(), None);
        assert!(!cache.release(3));
    }

    #[test]
    fn color_reads_the_working_copy_after_activation() {
        let mut cache = PaletteCache::new();
        cache.load(5, ramp(5)).unwrap();
        assert!(cache.activate(5));
        assert_eq!(cache.color(0), [5, 5, 5]);
        assert_eq!(cache.color(200), [5, 5, 5]);
    }

    #[test]
    fn color_wraps_modulo_sixteen() {
        let cache = PaletteCache::new();
        assert_eq!(cache.color(0), DEFAULT_PALETTE[0]);
        assert_eq!(cache.color(16), DEFAULT_PALETTE[0]);
        assert_eq!(cache.color(18), DEFAULT_PALETTE[2]);
    }

    #[test]
    fn default_palette_section_matches_the_const() {
        let tables = crate::tables::Tables::shipped_default();
        let section = tables.section(crate::tables::TAG_DEFAULT_PALETTE).unwrap();
        assert_eq!(section.len(), PALETTE_ENTRIES * 3);
        for (i, expected) in DEFAULT_PALETTE.iter().enumerate() {
            assert_eq!(&section[i * 3..i * 3 + 3], &expected[..]);
        }
    }

    #[test]
    fn gray_ramp_section_matches_the_const() {
        let tables = crate::tables::Tables::shipped_default();
        let section = tables.section(crate::tables::TAG_GRAY_RAMP).unwrap();
        assert_eq!(section, &DEFAULT_GRAY_RAMP[..]);
    }
}
