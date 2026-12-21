use alloc::string::String;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Settings {
    pub source_dir: String,
    pub background: bool,
    pub clouds: bool,
    pub waves: bool,
    pub sounds: bool,
    pub password: String,
    pub num_days: u8,
    pub introduction: u8,
    pub current_year: u16,
    pub current_month: u16,
    pub current_day: u16,
    pub start_time: u16,
}
