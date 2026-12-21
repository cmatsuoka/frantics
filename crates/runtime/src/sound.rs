use alloc::vec::Vec;

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct SoundEvent {
    pub id: u8,
}

pub const WAVE_ID_MIN: u8 = 1;
pub const WAVE_ID_MAX: u8 = 25;

#[derive(Clone, Debug)]
pub struct SoundQueue {
    enabled: bool,
    loaded: [bool; WAVE_ID_MAX as usize + 1],
    events: Vec<SoundEvent>,
}

impl Default for SoundQueue {
    fn default() -> Self {
        Self::new(true)
    }
}

impl SoundQueue {
    pub fn new(enabled: bool) -> Self {
        Self {
            enabled,
            loaded: [false; WAVE_ID_MAX as usize + 1],
            events: Vec::new(),
        }
    }

    pub fn set_enabled(&mut self, enabled: bool) {
        self.enabled = enabled;
        if !enabled {
            self.events.clear();
        }
    }

    pub fn enabled(&self) -> bool {
        self.enabled
    }

    pub fn set_loaded(&mut self, id: u8, loaded: bool) {
        if (WAVE_ID_MIN..=WAVE_ID_MAX).contains(&id) {
            self.loaded[id as usize] = loaded;
        }
    }

    pub fn is_loaded(&self, id: u8) -> bool {
        (WAVE_ID_MIN..=WAVE_ID_MAX).contains(&id) && self.loaded[id as usize]
    }

    pub fn play(&mut self, id: u8) -> bool {
        if !self.enabled || !self.is_loaded(id) {
            return false;
        }
        self.events.push(SoundEvent { id });
        true
    }

    pub fn pop(&mut self) -> Option<u8> {
        if self.events.is_empty() {
            None
        } else {
            Some(self.events.remove(0).id)
        }
    }

    pub fn clear(&mut self) {
        self.events.clear();
    }

    pub fn pending(&self) -> usize {
        self.events.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn playback_needs_enabled_and_loaded_slots() {
        let mut queue = SoundQueue::new(false);
        queue.set_loaded(1, true);
        assert!(!queue.play(1));
        queue.set_enabled(true);
        assert!(!queue.play(0));
        assert!(!queue.play(26));
        assert!(!queue.play(11));
        assert!(queue.play(1));
        assert_eq!(queue.pop(), Some(1));
        assert_eq!(queue.pop(), None);
    }

    #[test]
    fn events_are_fifo_and_disable_drops_them() {
        let mut queue = SoundQueue::new(true);
        for id in [25, 3, 14] {
            queue.set_loaded(id, true);
            assert!(queue.play(id));
        }
        assert_eq!(queue.pending(), 3);
        assert_eq!(queue.pop(), Some(25));
        assert_eq!(queue.pop(), Some(3));
        queue.set_enabled(false);
        assert_eq!(queue.pending(), 0);
        assert_eq!(queue.pop(), None);
    }
}
