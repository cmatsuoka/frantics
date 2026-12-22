use alloc::vec::Vec;

use antics_assets::ini::{self, Ini};

use crate::error::Error;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Settings {
    pub source_dir: Vec<u8>,
    pub background: bool,
    pub clouds: bool,
    pub waves: bool,
    pub sounds: bool,
    pub password: Vec<u8>,
    pub num_days: u8,
    pub introduction: u8,
    pub current_year: u16,
    pub current_month: u16,
    pub current_day: u16,
    pub start_time: u16,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            source_dir: Vec::new(),
            background: true,
            clouds: true,
            waves: true,
            sounds: true,
            password: Vec::new(),
            num_days: 1,
            introduction: 1,
            current_year: 0,
            current_month: 0,
            current_day: 0,
            start_time: 0,
        }
    }
}

impl Settings {
    pub fn parse(text: &[u8]) -> Result<Self, Error> {
        let ini = ini::parse(text)?;
        Ok(Self::from_ini(&ini))
    }

    pub fn from_ini(ini: &Ini) -> Self {
        let mut settings = Self::default();
        if let Some(value) = &ini.source_dir {
            settings.source_dir = value.clone();
        }
        if let Some(value) = ini.background {
            settings.background = value != 0;
        }
        if let Some(value) = ini.clouds {
            settings.clouds = value != 0;
        }
        if let Some(value) = ini.waves {
            settings.waves = value != 0;
        }
        if let Some(value) = ini.sounds {
            settings.sounds = value != 0;
        }
        if let Some(value) = &ini.password {
            settings.password = value.clone();
        }
        if let Some(value) = ini.num_days {
            settings.num_days = value as u8;
        }
        if let Some(value) = ini.introduction {
            settings.introduction = value as u8;
        }
        if let Some(value) = ini.current_year {
            settings.current_year = value as u16;
        }
        if let Some(value) = ini.current_month {
            settings.current_month = value as u16;
        }
        if let Some(value) = ini.current_day {
            settings.current_day = value as u16;
        }
        if let Some(value) = ini.start_time {
            settings.start_time = value as u16;
        }
        settings
    }

    pub const fn start_hour_minute(&self) -> (u8, u8) {
        (
            ((self.start_time / 100) % 100) as u8,
            (self.start_time % 100) as u8,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::corpus;

    #[test]
    fn reads_the_shipped_settings_file() {
        let text = corpus::read("SCRANTIC.INI");
        let settings = Settings::parse(&text).unwrap();
        assert_eq!(settings.source_dir, b"C:\\".to_vec());
        assert!(settings.background);
        assert!(settings.clouds);
        assert!(settings.waves);
        assert!(settings.sounds);
        assert_eq!(settings.password, b"".to_vec());
        assert_eq!(settings.num_days, 1);
        assert_eq!(settings.introduction, 1);
        assert_eq!(settings.current_year, 2021);
        assert_eq!(settings.current_month, 5);
        assert_eq!(settings.current_day, 10);
        assert_eq!(settings.start_time, 900);
        assert_eq!(settings.start_hour_minute(), (9, 0));
    }

    #[test]
    fn missing_keys_keep_defaults() {
        let settings =
            Settings::parse(b"[ScreenSaver.ScreenAntics]\r\nSounds=0\r\nStartTime=1345\r\n")
                .unwrap();
        assert!(!settings.sounds);
        assert!(settings.background);
        assert_eq!(settings.num_days, 1);
        assert_eq!(settings.start_time, 1345);
        assert_eq!(settings.start_hour_minute(), (13, 45));
    }

    #[test]
    fn garbage_lines_are_ignored_and_defaults_kept() {
        let settings = Settings::parse(b"[ScreenSaver.ScreenAntics]\r\nbroken\r\n").unwrap();
        assert_eq!(settings, Settings::default());
    }
}
