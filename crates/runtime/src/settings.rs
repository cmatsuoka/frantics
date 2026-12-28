//! Runtime settings decoded from the resource pack's INI section, with
//! defaults for any missing key.

use alloc::vec::Vec;

use antics_assets::ini::{self, Ini};

use crate::error::Error;

/// User-facing configuration: content toggles, playback clock seed, and the
/// asset directory hint.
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
            // Empty leaves relative lookups to the host; the shipped INI
            // supplies an absolute path.
            source_dir: Vec::new(),
            background: true,
            clouds: true,
            waves: true,
            sounds: true,
            password: Vec::new(),
            // Playlist day counter and introduction step both start at 1;
            // a zero from a malformed INI is treated as "not yet started".
            num_days: 1,
            introduction: 1,
            current_year: 0,
            current_month: 0,
            current_day: 0,
            start_time: 900,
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
        // Out-of-range integers narrow by truncation to fit their fields.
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

    /// Decodes the stored HHMM start time into a half-hour slot. Hours wrap mod
    /// 24; minutes 60..=69 roll into the next hour (wrapping mod 24), then the
    /// remaining minute rounds to :00 below 30 and :30 otherwise.
    pub const fn start_hour_minute(&self) -> (u8, u8) {
        let mut hour = ((self.start_time / 100) % 24) as u8;
        let minute = (self.start_time % 100) as u8;
        let minute = if minute >= 60 && minute <= 69 {
            hour = (hour + 1) % 24;
            0
        } else if minute < 30 {
            0
        } else {
            30
        };
        (hour, minute)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::corpus;

    const SHIPPED_INI: &[u8] = b"[ScreenSaver.ScreenAntics]\r\nSourceDir=C:\\\r\nBackground=1\r\nClouds=1\r\nWaves=1\r\nSounds=1\r\nPassword=\r\nNumDays=1\r\nIntroduction=1\r\nCurrentYear=2021\r\nCurrentMonth=5\r\nCurrentDay=10\r\nStartTime=900\r\n";

    fn assert_shipped_settings(settings: &Settings) {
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
    fn reads_the_shipped_settings_fixture() {
        let settings = Settings::parse(SHIPPED_INI).unwrap();
        assert_shipped_settings(&settings);
    }

    #[test]
    fn reads_the_shipped_settings_file() {
        let text = corpus::read("SCRANTIC.INI");
        let settings = Settings::parse(&text).unwrap();
        // The writer never emits SourceDir, so it is the one stable shipped key.
        assert_eq!(settings.source_dir, b"C:\\".to_vec());
    }

    #[test]
    fn missing_keys_keep_defaults() {
        let settings =
            Settings::parse(b"[ScreenSaver.ScreenAntics]\r\nSounds=0\r\nStartTime=1345\r\n")
                .unwrap();
        assert!(!settings.sounds);
        assert!(settings.background);
        assert!(settings.clouds);
        assert!(settings.waves);
        assert!(settings.source_dir.is_empty());
        assert!(settings.password.is_empty());
        assert_eq!(settings.num_days, 1);
        assert_eq!(settings.introduction, 1);
        assert_eq!(settings.current_year, 0);
        assert_eq!(settings.current_month, 0);
        assert_eq!(settings.current_day, 0);
        assert_eq!(settings.start_time, 1345);
        assert_eq!(settings.start_hour_minute(), (13, 30));

        let defaults = Settings::parse(b"[ScreenSaver.ScreenAntics]\r\nSounds=0\r\n").unwrap();
        assert_eq!(defaults.start_time, 900);
        assert_eq!(defaults.start_hour_minute(), (9, 0));
        assert_eq!(defaults.current_year, 0);
        assert_eq!(defaults.current_month, 0);
        assert_eq!(defaults.current_day, 0);
    }

    #[test]
    fn start_hour_minute_normalizes_to_half_hour_slots_and_wraps() {
        let settings = |start_time| Settings {
            start_time,
            ..Settings::default()
        };
        assert_eq!(settings(0).start_hour_minute(), (0, 0));
        assert_eq!(settings(1).start_hour_minute(), (0, 0));
        assert_eq!(settings(29).start_hour_minute(), (0, 0));
        assert_eq!(settings(30).start_hour_minute(), (0, 30));
        assert_eq!(settings(31).start_hour_minute(), (0, 30));
        assert_eq!(settings(59).start_hour_minute(), (0, 30));
        assert_eq!(settings(900).start_hour_minute(), (9, 0));
        assert_eq!(settings(1345).start_hour_minute(), (13, 30));
        assert_eq!(settings(1269).start_hour_minute(), (13, 0));
        assert_eq!(settings(1270).start_hour_minute(), (12, 30));
        assert_eq!(settings(1299).start_hour_minute(), (12, 30));
        assert_eq!(settings(2359).start_hour_minute(), (23, 30));
        assert_eq!(settings(2360).start_hour_minute(), (0, 0));
        assert_eq!(settings(2400).start_hour_minute(), (0, 0));
        assert_eq!(settings(2500).start_hour_minute(), (1, 0));
        assert_eq!(settings(65500).start_hour_minute(), (7, 0));
    }

    #[test]
    fn integer_values_narrow_by_truncation() {
        let settings = Settings::parse(
            b"[ScreenSaver.ScreenAntics]\r\nNumDays=300\r\nIntroduction=257\r\nCurrentYear=65537\r\nCurrentMonth=-1\r\nCurrentDay=-2\r\nStartTime=65537\r\n",
        )
        .unwrap();
        assert_eq!(settings.num_days, 44);
        assert_eq!(settings.introduction, 1);
        assert_eq!(settings.current_year, 1);
        assert_eq!(settings.current_month, 65535);
        assert_eq!(settings.current_day, 65534);
        assert_eq!(settings.start_time, 1);
        assert_eq!(settings.start_hour_minute(), (0, 0));
    }

    #[test]
    fn garbage_lines_are_ignored_and_defaults_kept() {
        let settings = Settings::parse(b"[ScreenSaver.ScreenAntics]\r\nbroken\r\n").unwrap();
        assert_eq!(settings, Settings::default());
    }
}
