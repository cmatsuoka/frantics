//! FIFO queue of pending wave playback requests. The runtime only records
//! what should play; the host drains the queue and issues actual sound.

use alloc::vec::Vec;

/// A single pending playback request naming one wave resource.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct SoundEvent {
    pub id: u8,
}

/// Valid wave id range from the spec; ids outside this band are ignored.
pub const WAVE_ID_MIN: u8 = 1;
pub const WAVE_ID_MAX: u8 = 25;

/// Tracks which waves are loaded and which playbacks are still pending.
/// Disabling or unloading a wave drops queued events for it immediately.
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

    /// Disabling drops all pending events; re-enabling starts from empty.
    pub fn set_enabled(&mut self, enabled: bool) {
        self.enabled = enabled;
        if !enabled {
            self.events.clear();
        }
    }

    pub fn enabled(&self) -> bool {
        self.enabled
    }

    /// Marks a wave as loaded/unloaded; unloading purges its queued events.
    pub fn set_loaded(&mut self, id: u8, loaded: bool) {
        if (WAVE_ID_MIN..=WAVE_ID_MAX).contains(&id) {
            self.loaded[id as usize] = loaded;
            if !loaded {
                self.events.retain(|event| event.id != id);
            }
        }
    }

    pub fn is_loaded(&self, id: u8) -> bool {
        (WAVE_ID_MIN..=WAVE_ID_MAX).contains(&id) && self.loaded[id as usize]
    }

    /// Queues a playback if enabled and the wave is loaded; returns false
    /// otherwise (id not queued).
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

    #[test]
    fn default_is_enabled_and_idle() {
        let mut queue = SoundQueue::default();
        assert!(queue.enabled());
        assert!(!queue.is_loaded(1));
        assert_eq!(queue.pending(), 0);
        assert_eq!(queue.pop(), None);
        assert!(!queue.play(1));
    }

    #[test]
    fn enabled_flag_roundtrips_through_new_and_set_enabled() {
        let mut queue = SoundQueue::new(false);
        assert!(!queue.enabled());
        queue.set_enabled(true);
        assert!(queue.enabled());
    }

    #[test]
    fn clear_drops_pending_events() {
        let mut queue = SoundQueue::new(true);
        for id in [1, 2, 3] {
            queue.set_loaded(id, true);
            assert!(queue.play(id));
        }
        assert_eq!(queue.pending(), 3);
        queue.clear();
        assert_eq!(queue.pending(), 0);
        assert_eq!(queue.pop(), None);
    }

    #[test]
    fn out_of_range_set_loaded_is_ignored() {
        let mut queue = SoundQueue::new(true);
        queue.set_loaded(0, true);
        queue.set_loaded(WAVE_ID_MAX + 1, true);
        assert!(!queue.is_loaded(0));
        assert!(!queue.is_loaded(WAVE_ID_MAX + 1));
        assert!(!queue.play(0));
        assert!(!queue.play(WAVE_ID_MAX + 1));
    }

    #[test]
    fn unloading_a_slot_blocks_playback() {
        let mut queue = SoundQueue::new(true);
        queue.set_loaded(7, true);
        assert!(queue.is_loaded(7));
        assert!(queue.play(7));
        queue.set_loaded(7, false);
        assert!(!queue.is_loaded(7));
        assert!(!queue.play(7));
    }

    #[test]
    fn unloading_purges_queued_events_for_that_id() {
        let mut queue = SoundQueue::new(true);
        for id in [25, 3] {
            queue.set_loaded(id, true);
            assert!(queue.play(id));
        }
        assert_eq!(queue.pending(), 2);
        queue.set_loaded(25, false);
        assert_eq!(queue.pending(), 1);
        assert_eq!(queue.pop(), Some(3));
        assert_eq!(queue.pop(), None);

        queue.set_loaded(25, true);
        assert!(queue.play(25));
        queue.set_loaded(25, false);
        assert_eq!(queue.pending(), 0);
        assert_eq!(queue.pop(), None);
    }
}
