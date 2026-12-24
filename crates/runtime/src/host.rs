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

pub trait Clock {
    fn now_ms(&self) -> u32;
    fn date(&self) -> Date;
    fn time(&self) -> Hm;
}

pub trait AssetSource {
    fn load(&self, name: &str) -> Option<&[u8]>;

    fn wave(&self, id: u8) -> Option<&[u8]> {
        let _ = id;
        None
    }
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum InputEvent {
    KeyDown(u32),
    Char(u32),
    ButtonDown { x: i32, y: i32, button: u8 },
    MouseMove { x: i32, y: i32, mask: u8 },
    ActivationLost,
}
