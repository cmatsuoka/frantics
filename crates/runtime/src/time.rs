//! Engine timekeeping: periodic actor slots, the 50 ms timer tick, a
//! quantum-stepped frame clock, and the master frame counter with its
//! per-frame countdowns. All deadline math is wrap-safe over `u32` millis.

/// Timer tick period in milliseconds.
pub const TIMER_PERIOD_MS: u32 = 50;
/// Frame-clock step; each advance moves `frame_clock` forward by this much.
pub const QUANTUM_MS: u32 = 4;
/// Master frame period in milliseconds.
pub const MASTER_PERIOD_MS: u32 = 16;
/// Number of independent periodic actor slots on the clock.
pub const ACTOR_SLOTS: usize = 5;
/// Divisor pair fixing the quantum: 1000 / (KNOB * 18) = 4 ms.
pub const CLOCK_RATE_KNOB: u32 = 13;

/// Frames a wipe transition stays gated after being requested.
pub const WIPE_GATE_RELOAD: u8 = 4;
/// Frames the water animation step counter is reloaded with.
pub const WATER_STEP_RELOAD: u8 = 10;
/// Frames the prop phase counter is reloaded with.
pub const PROP_PHASE_RELOAD: u8 = 4;

/// Receives actor firings as clock slots expire.
pub trait ActorSink {
    fn fire(&mut self, slot: usize);
}

/// Wrap-safe "deadline has arrived": treats distances within half the `u32`
/// range as forward in time, so elapsed math survives counter wrap.
#[inline]
fn reached(deadline: u32, now: u32) -> bool {
    now.wrapping_sub(deadline) < 0x8000_0000
}

/// Wrap-safe strict less-than over the same half-range notion of time.
#[inline]
fn strictly_before(a: u32, b: u32) -> bool {
    let delta = b.wrapping_sub(a);
    delta != 0 && delta < 0x8000_0000
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
struct Actor {
    period: u32,
    due: u32,
    active: bool,
}

/// Driver for the actor slots and the frame clock. The first `advance` only
/// resyncs: deadlines are re-stamped to `now` without firing. Every later
/// advance fires each due period exactly once — missed periods are caught up
/// in order, never skipped, and the math survives `u32` wrap.
#[derive(Clone, Debug)]
pub struct Clock {
    now: u32,
    /// Advances only in whole quanta until it catches up to `now` (it may
    /// overshoot by less than one quantum); scripts sample this.
    frame_clock: u32,
    resync: bool,
    quantum: u32,
    actors: [Actor; ACTOR_SLOTS],
}

impl Clock {
    pub fn new(now: u32) -> Self {
        Self {
            now,
            frame_clock: now,
            resync: true,
            quantum: 1000 / (CLOCK_RATE_KNOB * 18),
            actors: [Actor {
                period: 0,
                due: 0,
                active: false,
            }; ACTOR_SLOTS],
        }
    }

    pub fn now(&self) -> u32 {
        self.now
    }

    pub fn frame_clock(&self) -> u32 {
        self.frame_clock
    }

    pub const fn quantum(&self) -> u32 {
        self.quantum
    }

    /// Arm a slot; a zero period deactivates it. The deadline is stamped at
    /// `now`, so the next `advance` fires it immediately and from then on it
    /// fires once per period.
    pub fn set_actor(&mut self, slot: usize, period_ms: u32) {
        if slot < ACTOR_SLOTS {
            self.actors[slot] = Actor {
                period: period_ms,
                due: self.now,
                active: period_ms != 0,
            };
        }
    }

    pub fn clear_actor(&mut self, slot: usize) {
        if slot < ACTOR_SLOTS {
            self.actors[slot].active = false;
        }
    }

    /// Move time to `now`, firing every due actor period and stepping
    /// `frame_clock` in quanta until it reaches `now`.
    pub fn advance(&mut self, now: u32, sink: &mut dyn ActorSink) {
        if self.resync {
            self.now = now;
            self.frame_clock = now;
            for actor in &mut self.actors {
                if actor.active {
                    actor.due = now;
                }
            }
            self.resync = false;
            return;
        }
        for slot in 0..ACTOR_SLOTS {
            let actor = &mut self.actors[slot];
            if !actor.active {
                continue;
            }
            while reached(actor.due, now) {
                actor.due = actor.due.wrapping_add(actor.period);
                sink.fire(slot);
            }
        }
        while strictly_before(self.frame_clock, now) {
            self.frame_clock = self.frame_clock.wrapping_add(self.quantum);
        }
        self.now = now;
    }
}

/// Standalone 50 ms tick counter used by effects that just need a coarse
/// beat rather than a full actor slot.
#[derive(Clone, Debug)]
pub struct Timer {
    next_due: u32,
}

impl Timer {
    pub fn start(now: u32) -> Self {
        Self {
            next_due: now.wrapping_add(TIMER_PERIOD_MS),
        }
    }

    /// Returns how many 50 ms ticks have elapsed since the last poll,
    /// advancing the deadline past each of them (wrap-safe).
    pub fn poll(&mut self, now: u32) -> u32 {
        let mut count = 0;
        while reached(self.next_due, now) {
            self.next_due = self.next_due.wrapping_add(TIMER_PERIOD_MS);
            count += 1;
        }
        count
    }
}

/// Per-frame master state ticked by the 16 ms actor: a free-running frame
/// counter plus countdown latches that gate transitions and animations.
/// Countdowns floor at zero; reload methods re-arm them.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Master {
    pub frame_counter: u32,
    pub wipe_gate: u8,
    pub cooldown: u16,
    pub prop_phase: u8,
    pub water_step: u8,
    pub dead: u8,
}

impl Master {
    /// One master tick: bump the frame counter and decrement every latch.
    pub fn fire(&mut self) {
        self.frame_counter = self.frame_counter.wrapping_add(1);
        if self.wipe_gate != 0 {
            self.wipe_gate -= 1;
        }
        if self.cooldown != 0 {
            self.cooldown -= 1;
        }
        if self.prop_phase != 0 {
            self.prop_phase -= 1;
        }
        if self.water_step != 0 {
            self.water_step -= 1;
        }
        if self.dead != 0 {
            self.dead -= 1;
        }
    }

    pub fn request_wipe(&mut self) {
        self.wipe_gate = WIPE_GATE_RELOAD;
    }

    pub fn reload_water(&mut self) {
        self.water_step = WATER_STEP_RELOAD;
    }

    pub fn reload_prop_phase(&mut self) {
        self.prop_phase = PROP_PHASE_RELOAD;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Default)]
    struct Trace {
        firings: alloc::vec::Vec<(usize, u32)>,
        time: u32,
    }

    impl ActorSink for Trace {
        fn fire(&mut self, slot: usize) {
            self.firings.push((slot, self.time));
        }
    }

    fn run(clock: &mut Clock, trace: &mut Trace, now: u32) {
        trace.time = now;
        clock.advance(now, trace);
    }

    #[test]
    fn resync_holds_the_first_step() {
        let mut clock = Clock::new(1000);
        clock.set_actor(0, MASTER_PERIOD_MS);
        clock.set_actor(1, TIMER_PERIOD_MS);
        let mut trace = Trace::default();
        run(&mut clock, &mut trace, 1000);
        assert!(trace.firings.is_empty());
        run(&mut clock, &mut trace, 1050);
        // Period-16 actor catches up from the stamped due of 1000:
        // 1000, 1016, 1032, 1048. The 50 ms actor fires at 1000 and 1050.
        assert_eq!(trace.firings.len(), 6);
        assert_eq!(
            trace
                .firings
                .iter()
                .map(|fire| fire.0)
                .collect::<alloc::vec::Vec<_>>(),
            alloc::vec![0, 0, 0, 0, 1, 1]
        );
    }

    #[test]
    fn actor_catch_up_never_skips_a_firing() {
        let mut clock = Clock::new(0);
        clock.set_actor(2, 10);
        let mut trace = Trace::default();
        run(&mut clock, &mut trace, 0);
        trace.firings.clear();
        run(&mut clock, &mut trace, 25);
        assert_eq!(trace.firings.len(), 3);
        assert!(trace.firings.iter().all(|fire| fire.0 == 2));
    }

    #[test]
    fn frame_clock_advances_by_quantum() {
        let mut clock = Clock::new(0);
        let mut trace = Trace::default();
        run(&mut clock, &mut trace, 0);
        run(&mut clock, &mut trace, 25);
        assert_eq!(clock.quantum(), 4);
        assert_eq!(clock.frame_clock(), 28);
        assert_eq!(clock.now(), 25);
    }

    #[test]
    fn timer_counts_fifty_ms_slots() {
        let mut timer = Timer::start(100);
        assert_eq!(timer.poll(149), 0);
        assert_eq!(timer.poll(150), 1);
        assert_eq!(timer.poll(200), 1);
        assert_eq!(timer.poll(400), 4);
    }

    #[test]
    fn actor_catch_up_crosses_wrap() {
        let start = u32::MAX - 5;
        let mut clock = Clock::new(start);
        clock.set_actor(0, 10);
        let mut trace = Trace::default();
        run(&mut clock, &mut trace, start);
        trace.firings.clear();
        let now = start.wrapping_add(25);
        run(&mut clock, &mut trace, now);
        assert_eq!(trace.firings.len(), 3);
        assert_eq!(clock.actors[0].due, start.wrapping_add(30));
        run(&mut clock, &mut trace, start.wrapping_add(30));
        assert_eq!(trace.firings.len(), 4);
        assert_eq!(clock.actors[0].due, start.wrapping_add(40));
    }

    #[test]
    fn frame_clock_advances_across_wrap() {
        let start = u32::MAX - 3;
        let mut clock = Clock::new(start);
        let mut trace = Trace::default();
        run(&mut clock, &mut trace, start);
        let now = start.wrapping_add(25);
        run(&mut clock, &mut trace, now);
        assert_eq!(clock.frame_clock(), start.wrapping_add(28));
        assert_eq!(clock.now(), now);
    }

    #[test]
    fn timer_counts_slots_across_wrap() {
        let start = u32::MAX - 100;
        let mut timer = Timer::start(start);
        assert_eq!(timer.poll(start.wrapping_add(49)), 0);
        assert_eq!(timer.poll(start.wrapping_add(50)), 1);
        assert_eq!(timer.poll(start.wrapping_add(200)), 3);
    }

    #[test]
    fn master_countdowns_floor_at_zero() {
        let mut master = Master::default();
        master.request_wipe();
        master.cooldown = 2;
        master.dead = 1;
        for _ in 0..6 {
            master.fire();
        }
        assert_eq!(master.frame_counter, 6);
        assert_eq!(master.wipe_gate, 0);
        assert_eq!(master.cooldown, 0);
        assert_eq!(master.dead, 0);
        master.reload_water();
        master.fire();
        assert_eq!(master.water_step, WATER_STEP_RELOAD - 1);
    }
}
