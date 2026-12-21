pub type Rgb = [u8; 3];
pub type Palette = [Rgb; PALETTE_ENTRIES];

pub const PALETTE_ENTRIES: usize = 16;
pub const ZERO: Palette = [[0, 0, 0]; PALETTE_ENTRIES];
pub const HANDLE_SLOTS: usize = 9;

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

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PaletteCache {
    working: Palette,
    active: Option<u32>,
    slots: [Option<(u32, Palette)>; HANDLE_SLOTS],
}

impl Default for PaletteCache {
    fn default() -> Self {
        Self {
            working: DEFAULT_PALETTE,
            active: None,
            slots: [None; HANDLE_SLOTS],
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

    pub fn load(&mut self, handle: u32, colors: Palette) -> Result<(), crate::error::Error> {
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
                return true;
            }
        }
        false
    }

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
        for handle in 1..=HANDLE_SLOTS as u32 {
            cache.load(handle, ramp(handle as u8)).unwrap();
        }
        assert_eq!(
            cache.load(99, ramp(0)),
            Err(crate::error::Error::PaletteCacheFull)
        );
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
    fn release_keeps_the_working_copy_and_unknown_activate_is_a_no_op() {
        let mut cache = PaletteCache::new();
        cache.load(3, ramp(3)).unwrap();
        cache.activate(3);
        assert!(!cache.activate(4));
        assert!(cache.release(3));
        assert_eq!(cache.working()[0], [3, 3, 3]);
        assert_eq!(cache.active_handle(), Some(3));
        assert!(!cache.release(3));
    }

    #[test]
    fn color_wraps_modulo_sixteen() {
        let cache = PaletteCache::new();
        assert_eq!(cache.color(0), DEFAULT_PALETTE[0]);
        assert_eq!(cache.color(16), DEFAULT_PALETTE[0]);
        assert_eq!(cache.color(18), DEFAULT_PALETTE[2]);
    }
}
