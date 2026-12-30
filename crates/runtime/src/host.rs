//! The host-facing boundary: clocks, assets, and input events the engine
//! consumes. Implementations are provided by each presenter (WASM, native).

use alloc::string::String;
use alloc::vec::Vec;

/// Calendar date supplied by the host clock.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct Date {
    pub year: u16,
    pub month: u8,
    pub day: u8,
}

impl Date {
    pub const fn new(year: u16, month: u8, day: u8) -> Self {
        Self { year, month, day }
    }
}

/// Wall-clock hour and minute.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct Hm {
    pub hour: u8,
    pub minute: u8,
}

impl Hm {
    pub const fn new(hour: u8, minute: u8) -> Self {
        Self { hour, minute }
    }
}

/// Time provider for scheduling and time-of-day scene selection.
pub trait Clock {
    /// Monotonic milliseconds since an arbitrary host-defined epoch.
    fn now_ms(&self) -> u32;
    fn date(&self) -> Date;
    fn time(&self) -> Hm;
}

/// Named access to the resource pack. The runtime never touches the
/// filesystem itself; everything arrives as bytes keyed by record name.
pub trait AssetSource {
    fn load(&self, name: &str) -> Option<&[u8]>;

    /// Every record name in the pack (including loose overrides), used to
    /// derive content the pack does not carry explicitly.
    fn list(&self) -> Vec<String>;

    /// Sound data by wave id; defaults to unavailable so hosts without audio
    /// still run the full engine.
    fn wave(&self, id: u8) -> Option<&[u8]> {
        let _ = id;
        None
    }
}

/// User input delivered to the engine each frame.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum InputEvent {
    KeyDown(u32),
    Char(u32),
    ButtonDown { x: i32, y: i32, button: u8 },
    MouseMove { x: i32, y: i32, mask: u8 },
    /// The host window lost focus or was deactivated.
    ActivationLost,
}
