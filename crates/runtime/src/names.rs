//! Engine-convention asset names. The pack's load manifest (`FILES.VIN`)
//! is the primary source; explicit `FILR` (filenames) and `BMOV` (backdrop
//! movies) table sections fill any slot the manifest leaves out, and the
//! session palette falls back to the archive's single `.PAL` record. Names
//! are never compiled into the engine.

use alloc::string::String;
use alloc::vec::Vec;

use antics_assets::tables::{
    parse_background_movies, parse_file_names, Tables, TAG_BACKGROUND_MOVIES, TAG_FILE_NAMES,
};
use antics_assets::vin;
use antics_assets::VIN_RECORD;

use crate::error::Error;
use crate::host::AssetSource;

/// Resolved names for the engine's convention files and backdrop movies.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SceneNames {
    /// Session palette record (`.PAL`).
    pub palette: String,
    /// Startup scene shown before the first show build (`.SCR`).
    pub intro: String,
    /// Wipe row sprite bitmap (`.BMP`).
    pub walk_objects: String,
    /// Day backdrop movie variants, sorted by name.
    pub day: Vec<String>,
    /// Night backdrop movie.
    pub night: String,
    /// Shared frame/object table bitmap (`.BMP`).
    pub shared: String,
    /// Day-overlay animation bitmap (`.BMP`), absent when the pack declares none.
    pub day_overlay: Option<String>,
    /// Sprite-overlay animation bitmap (the seasonal event sprites),
    /// absent when the pack declares none.
    pub sprite_overlay: Option<String>,
    /// Clouds bitmap (`.BMP`), absent when the pack declares none
    /// (recorded for the pack convention only).
    pub clouds: Option<String>,
}

/// Resolves the engine's names from the pack: manifest roles first, then
/// the `FILR`/`BMOV` sections, then the unique-`.PAL` assignment rule when
/// neither manifest nor `FILR` declares a palette name. A declared name is
/// authoritative and fails at load time when no record carries it.
pub fn resolve(tables: &Tables, source: &dyn AssetSource) -> Result<SceneNames, Error> {
    let manifest = match source.load(VIN_RECORD) {
        Some(payload) => Some(vin::manifest(payload)?),
        None => None,
    };
    let files = match tables.section(TAG_FILE_NAMES) {
        Some(section) => Some(parse_file_names(section)?),
        None => None,
    };
    let movies = match tables.section(TAG_BACKGROUND_MOVIES) {
        Some(section) => Some(parse_background_movies(section)?),
        None => None,
    };
    let records = source.list();

    let palette = literal(
        manifest.as_ref().map(|m| m.palette.as_slice()),
        files.as_ref().and_then(|f| f.palette.as_deref()),
        &records,
    )
    .or_else(|| unique_palette(&records))
    .ok_or(Error::InvalidTables)?;
    let intro = literal(
        manifest.as_ref().map(|m| m.intro.as_slice()),
        files.as_ref().and_then(|f| f.intro.as_deref()),
        &records,
    )
    .or_else(|| movies.as_ref().map(|m| canonical(&m.intro, &records)))
    .ok_or(Error::InvalidTables)?;
    let walk_objects = literal(
        manifest.as_ref().map(|m| m.walk_objects.as_slice()),
        files.as_ref().and_then(|f| f.walk_objects.as_deref()),
        &records,
    )
    .ok_or(Error::InvalidTables)?;
    let shared = literal(
        manifest.as_ref().map(|m| m.shared.as_slice()),
        files.as_ref().and_then(|f| f.shared.as_deref()),
        &records,
    )
    .ok_or(Error::InvalidTables)?;
    let sprite_overlay = literal(
        manifest.as_ref().map(|m| m.sprite_overlay.as_slice()),
        files.as_ref().and_then(|f| f.sprite_overlay.as_deref()),
        &records,
    );
    let day_overlay = literal(
        manifest.as_ref().and_then(|m| m.day_overlay.as_deref()),
        files.as_ref().and_then(|f| f.day_overlay.as_deref()),
        &records,
    );
    let clouds = literal(
        manifest.as_ref().map(|m| m.clouds.as_slice()),
        files.as_ref().and_then(|f| f.clouds.as_deref()),
        &records,
    );

    let day = match manifest.as_ref() {
        Some(m) => expand(&m.day, &records),
        None => Vec::new(),
    };
    let day = if day.is_empty() {
        movies
            .as_ref()
            .map(|m| m.day.iter().map(|name| canonical(name, &records)).collect())
            .ok_or(Error::InvalidTables)?
    } else {
        day
    };
    let night = match manifest.as_ref() {
        Some(m) => expand(&m.night, &records).into_iter().next(),
        None => None,
    }
    .or_else(|| movies.as_ref().map(|m| canonical(&m.night, &records)))
    .ok_or(Error::InvalidTables)?;

    Ok(SceneNames {
        palette,
        intro,
        walk_objects,
        day,
        night,
        shared,
        day_overlay,
        sprite_overlay,
        clouds,
    })
}

/// Picks a name from the manifest slot or the `FILR` slot, treating the
/// slot as a wildcard pattern: the alphabetically first matching record
/// wins, otherwise the raw name is kept (and fails at load time when no
/// record carries it).
fn literal(manifest: Option<&[u8]>, file: Option<&str>, records: &[String]) -> Option<String> {
    let pattern: &[u8] = match manifest {
        Some(bytes) => bytes,
        None => file?.as_bytes(),
    };
    if let Some(found) = expand(pattern, records).into_iter().next() {
        return Some(found);
    }
    match manifest {
        Some(bytes) => Some(String::from(core::str::from_utf8(bytes).ok()?)),
        None => Some(String::from(file?)),
    }
}

/// Expands a manifest pattern against the archive's record names, sorted
/// for deterministic selection.
fn expand(pattern: &[u8], records: &[String]) -> Vec<String> {
    let mut matches: Vec<String> = records
        .iter()
        .filter(|record| vin::matches(pattern, record.as_bytes()))
        .cloned()
        .collect();
    for i in 1..matches.len() {
        let mut j = i;
        while j > 0
            && compare_names(&matches[j], &matches[j - 1]) == core::cmp::Ordering::Less
        {
            matches.swap(j, j - 1);
            j -= 1;
        }
    }
    matches
}

fn compare_names(a: &str, b: &str) -> core::cmp::Ordering {
    a.bytes()
        .map(|byte| byte.to_ascii_uppercase())
        .cmp(b.bytes().map(|byte| byte.to_ascii_uppercase()))
        .then_with(|| a.cmp(b))
}

/// Replaces `name` with the matching archive record's spelling, or keeps
/// it when no record matches.
fn canonical(name: &str, records: &[String]) -> String {
    records
        .iter()
        .find(|record| record.eq_ignore_ascii_case(name))
        .cloned()
        .unwrap_or_else(|| String::from(name))
}

fn unique_palette(records: &[String]) -> Option<String> {
    let mut found: Option<String> = None;
    for record in records {
        let bytes = record.as_bytes();
        if bytes.len() >= 4 && bytes[bytes.len() - 4..].eq_ignore_ascii_case(b".PAL") {
            if found.is_some() {
                return None;
            }
            found = Some(record.clone());
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec;
    use antics_assets::archive::Archive;
    use antics_assets::tables::{
        encode_background_movies, encode_file_names, BackgroundMovieNames, FileNames, Tables,
        TAG_BACKGROUND_MOVIES, TAG_FILE_NAMES,
    };

    struct CorpusSource<'a>(&'a Archive);

    impl AssetSource for CorpusSource<'_> {
        fn load(&self, name: &str) -> Option<&[u8]> {
            self.0.get(name).map(|record| record.payload.as_slice())
        }

        fn list(&self) -> Vec<String> {
            self.0
                .records
                .iter()
                .map(|record| record.name.clone())
                .collect()
        }
    }

    struct MapSource(Vec<(String, Vec<u8>)>);

    impl MapSource {
        fn new(entries: &[(&str, Vec<u8>)]) -> Self {
            Self(
                entries
                    .iter()
                    .map(|(name, payload)| (String::from(*name), payload.clone()))
                    .collect(),
            )
        }

        fn names(entries: &[&str]) -> Self {
            Self::new(
                &entries
                    .iter()
                    .map(|name| (*name, Vec::new()))
                    .collect::<Vec<_>>(),
            )
        }
    }

    impl AssetSource for MapSource {
        fn load(&self, name: &str) -> Option<&[u8]> {
            self.0
                .iter()
                .find(|(key, _)| key.eq_ignore_ascii_case(name))
                .map(|(_, payload)| payload.as_slice())
        }

        fn list(&self) -> Vec<String> {
            self.0.iter().map(|(name, _)| name.clone()).collect()
        }
    }

    fn archive() -> Archive {
        let map = crate::corpus::read("RESOURCE.MAP");
        let data = crate::corpus::read("RESOURCE.001");
        Archive::parse(&map, &data).unwrap()
    }

    fn manifest_payload(lines: &[&str]) -> Vec<u8> {
        let mut out = Vec::new();
        for line in lines {
            out.extend_from_slice(line.as_bytes());
            out.extend_from_slice(b"\r\n");
        }
        out
    }

    #[test]
    fn pristine_pack_resolves_the_shipped_names() {
        let archive = archive();
        let source = CorpusSource(&archive);
        let names = resolve(&antics_default_pack::tables(), &source).unwrap();
        assert_eq!(names.palette, "JOHNCAST.PAL");
        assert_eq!(names.intro, "INTRO.SCR");
        assert_eq!(names.walk_objects, "JOHNWALK.BMP");
        assert_eq!(
            names.day,
            vec![
                String::from("OCEAN00.SCR"),
                String::from("OCEAN01.SCR"),
                String::from("OCEAN02.SCR"),
            ]
        );
        assert_eq!(names.night, "NIGHT.SCR");
        assert_eq!(names.shared, "BACKGRND.BMP");
        assert_eq!(names.day_overlay.as_deref(), Some("MRAFT.BMP"));
        assert_eq!(names.sprite_overlay.as_deref(), Some("HOLIDAY.BMP"));
        assert_eq!(names.clouds.as_deref(), Some("CLOUDS.BMP"));
    }

    #[test]
    fn manifest_roles_make_any_record_names_work() {
        let manifest = manifest_payload(&[
            "myintro.scr",
            "mypal.pal",
            "mywalk.bmp",
            "day*.scr",
            "night*.scr",
            "myshared.bmp",
            "myclouds.bmp",
            "myoverlay.bmp",
            "*.ads",
            "myoverlay.bmp",
        ]);
        let source = MapSource::new(&[
            ("FILES.VIN", manifest),
            ("MYINTRO.SCR", Vec::new()),
            ("MYPAL.PAL", Vec::new()),
            ("MYWALK.BMP", Vec::new()),
            ("DAY01.SCR", Vec::new()),
            ("DAY00.SCR", Vec::new()),
            ("NIGHTX.SCR", Vec::new()),
            ("MYSHARED.BMP", Vec::new()),
            ("MYOVERLAY.BMP", Vec::new()),
            ("MYHOLIDAY.BMP", Vec::new()),
            ("MYCLOUDS.BMP", Vec::new()),
        ]);
        let names = resolve(&Tables::default(), &source).unwrap();
        assert_eq!(names.palette, "MYPAL.PAL");
        assert_eq!(names.intro, "MYINTRO.SCR");
        assert_eq!(names.walk_objects, "MYWALK.BMP");
        assert_eq!(
            names.day,
            vec![String::from("DAY00.SCR"), String::from("DAY01.SCR")]
        );
        assert_eq!(names.night, "NIGHTX.SCR");
        assert_eq!(names.shared, "MYSHARED.BMP");
        assert_eq!(names.day_overlay.as_deref(), Some("MYOVERLAY.BMP"));
        assert_eq!(names.sprite_overlay.as_deref(), Some("MYOVERLAY.BMP"));
        assert_eq!(names.clouds.as_deref(), Some("MYCLOUDS.BMP"));
    }

    #[test]
    fn tables_fill_slots_when_the_manifest_is_absent() {
        let source = MapSource::names(&[
            "JOHNCAST.PAL",
            "INTRO.SCR",
            "JOHNWALK.BMP",
            "A.SCR",
            "B.SCR",
            "BACKGRND.BMP",
            "MRAFT.BMP",
            "HOLIDAY.BMP",
            "CLOUDS.BMP",
        ]);
        let mut tables = antics_default_pack::tables();
        let movies = encode_background_movies(&BackgroundMovieNames {
            day: ["A.SCR", "A.SCR", "A.SCR"],
            night: "B.SCR",
            intro: "INTRO.SCR",
        });
        tables.set_section(TAG_BACKGROUND_MOVIES, movies);
        let names = resolve(&tables, &source).unwrap();
        assert_eq!(names.palette, "JOHNCAST.PAL");
        assert_eq!(names.day, vec![String::from("A.SCR"); 3]);
        assert_eq!(names.night, "B.SCR");
        assert_eq!(names.day_overlay.as_deref(), Some("MRAFT.BMP"));
    }

    #[test]
    fn manifest_day_overlay_line_beats_the_table_fallback() {
        let manifest = manifest_payload(&[
            "intro.scr",
            "johncast.pal",
            "johnwalk.bmp",
            "ocean*.scr",
            "night*.scr",
            "backgrnd.bmp",
            "clouds.bmp",
            "holiday.bmp",
            "*.ads",
            "customoverlay.bmp",
        ]);
        let source = MapSource::new(&[
            ("FILES.VIN", manifest),
            ("INTRO.SCR", Vec::new()),
            ("JOHNCAST.PAL", Vec::new()),
            ("JOHNWALK.BMP", Vec::new()),
            ("OCEAN00.SCR", Vec::new()),
            ("NIGHT.SCR", Vec::new()),
            ("BACKGRND.BMP", Vec::new()),
            ("CUSTOMOVERLAY.BMP", Vec::new()),
            ("HOLIDAY.BMP", Vec::new()),
            ("CLOUDS.BMP", Vec::new()),
        ]);
        let names = resolve(&antics_default_pack::tables(), &source).unwrap();
        assert_eq!(names.day_overlay.as_deref(), Some("CUSTOMOVERLAY.BMP"));
    }

    #[test]
    fn palette_falls_back_to_the_unique_pal_record() {
        let source = MapSource::names(&[
            "MY.PAL",
            "INTRO.SCR",
            "JOHNWALK.BMP",
            "OCEAN00.SCR",
            "NIGHT.SCR",
            "BACKGRND.BMP",
            "MRAFT.BMP",
            "HOLIDAY.BMP",
            "CLOUDS.BMP",
        ]);
        let mut tables = Tables::default();
        let files = FileNames {
            palette: None,
            intro: Some(String::from("INTRO.SCR")),
            walk_objects: Some(String::from("JOHNWALK.BMP")),
            shared: Some(String::from("BACKGRND.BMP")),
            day_overlay: Some(String::from("MRAFT.BMP")),
            sprite_overlay: Some(String::from("HOLIDAY.BMP")),
            clouds: Some(String::from("CLOUDS.BMP")),
        };
        tables.set_section(TAG_FILE_NAMES, encode_file_names(&files).unwrap());
        let movies = encode_background_movies(&BackgroundMovieNames {
            day: ["OCEAN00.SCR", "OCEAN00.SCR", "OCEAN00.SCR"],
            night: "NIGHT.SCR",
            intro: "INTRO.SCR",
        });
        tables.set_section(TAG_BACKGROUND_MOVIES, movies);
        let names = resolve(&tables, &source).unwrap();
        assert_eq!(names.palette, "MY.PAL");

        // Two palette records make the assignment ambiguous.
        let ambiguous = MapSource::names(&["A.PAL", "B.PAL"]);
        assert_eq!(resolve(&tables, &ambiguous), Err(Error::InvalidTables));
    }

    #[test]
    fn manifest_beats_table_sections_for_the_same_slot() {
        let manifest = manifest_payload(&[
            "intro.scr",
            "johncast.pal",
            "johnwalk.bmp",
            "day*.scr",
            "night*.scr",
            "backgrnd.bmp",
            "clouds.bmp",
            "holiday.bmp",
            "*.ads",
            "mraft.bmp",
        ]);
        let source = MapSource::new(&[
            ("FILES.VIN", manifest),
            ("INTRO.SCR", Vec::new()),
            ("JOHNCAST.PAL", Vec::new()),
            ("JOHNWALK.BMP", Vec::new()),
            ("DAY00.SCR", Vec::new()),
            ("NIGHT.SCR", Vec::new()),
            ("BACKGRND.BMP", Vec::new()),
            ("MRAFT.BMP", Vec::new()),
            ("HOLIDAY.BMP", Vec::new()),
            ("CLOUDS.BMP", Vec::new()),
        ]);
        let mut tables = antics_default_pack::tables();
        let movies = encode_background_movies(&BackgroundMovieNames {
            day: ["WRONG.SCR", "WRONG.SCR", "WRONG.SCR"],
            night: "WRONGNIGHT.SCR",
            intro: "WRONGINTRO.SCR",
        });
        tables.set_section(TAG_BACKGROUND_MOVIES, movies);
        let files = FileNames {
            palette: Some(String::from("WRONGPAL.PAL")),
            intro: Some(String::from("WRONGINTRO.SCR")),
            walk_objects: Some(String::from("WRONGWALK.BMP")),
            shared: Some(String::from("WRONGSHARED.BMP")),
            day_overlay: Some(String::from("WRONGOVERLAY.BMP")),
            sprite_overlay: Some(String::from("WRONGHOLIDAY.BMP")),
            clouds: Some(String::from("WRONGCLOUDS.BMP")),
        };
        tables.set_section(TAG_FILE_NAMES, encode_file_names(&files).unwrap());
        let names = resolve(&tables, &source).unwrap();
        assert_eq!(names.palette, "JOHNCAST.PAL");
        assert_eq!(names.intro, "INTRO.SCR");
        assert_eq!(names.walk_objects, "JOHNWALK.BMP");
        assert_eq!(names.day, vec![String::from("DAY00.SCR")]);
        assert_eq!(names.night, "NIGHT.SCR");
        assert_eq!(names.shared, "BACKGRND.BMP");
        assert_eq!(names.day_overlay.as_deref(), Some("MRAFT.BMP"));
        assert_eq!(names.sprite_overlay.as_deref(), Some("HOLIDAY.BMP"));
        assert_eq!(names.clouds.as_deref(), Some("CLOUDS.BMP"));
    }

    #[test]
    fn absent_sprite_overlay_slot_resolves_without_a_name() {
        let source = MapSource::names(&[
            "JOHNCAST.PAL",
            "INTRO.SCR",
            "JOHNWALK.BMP",
            "A.SCR",
            "B.SCR",
            "BACKGRND.BMP",
            "MRAFT.BMP",
            "CLOUDS.BMP",
        ]);
        let mut tables = Tables::default();
        let files = FileNames {
            palette: Some(String::from("JOHNCAST.PAL")),
            intro: Some(String::from("INTRO.SCR")),
            walk_objects: Some(String::from("JOHNWALK.BMP")),
            shared: Some(String::from("BACKGRND.BMP")),
            day_overlay: Some(String::from("MRAFT.BMP")),
            sprite_overlay: None,
            clouds: Some(String::from("CLOUDS.BMP")),
        };
        tables.set_section(TAG_FILE_NAMES, encode_file_names(&files).unwrap());
        let movies = encode_background_movies(&BackgroundMovieNames {
            day: ["A.SCR", "A.SCR", "A.SCR"],
            night: "B.SCR",
            intro: "INTRO.SCR",
        });
        tables.set_section(TAG_BACKGROUND_MOVIES, movies);
        let names = resolve(&tables, &source).unwrap();
        assert_eq!(names.sprite_overlay, None);
    }

    #[test]
    fn manifest_patterns_expand_in_single_name_slots() {
        let manifest = manifest_payload(&[
            "myint*.scr",
            "my*.pal",
            "mywalk.bmp",
            "day*.scr",
            "night*.scr",
            "myshared.bmp",
            "myclouds.bmp",
            "myoverlay.bmp",
            "*.ads",
        ]);
        let source = MapSource::new(&[
            ("FILES.VIN", manifest),
            ("MYINTRO.SCR", Vec::new()),
            ("MYOTHER.PAL", Vec::new()),
            ("MYPAL.PAL", Vec::new()),
            ("MYWALK.BMP", Vec::new()),
            ("DAY01.SCR", Vec::new()),
            ("NIGHTX.SCR", Vec::new()),
            ("MYSHARED.BMP", Vec::new()),
            ("MYHOLIDAY.BMP", Vec::new()),
            ("MYCLOUDS.BMP", Vec::new()),
        ]);
        let names = resolve(&Tables::default(), &source).unwrap();
        assert_eq!(names.intro, "MYINTRO.SCR");
        assert_eq!(names.palette, "MYOTHER.PAL");
        assert_eq!(names.day, vec![String::from("DAY01.SCR")]);
        assert_eq!(names.night, "NIGHTX.SCR");
    }

    #[test]
    fn expand_sorts_case_insensitively() {
        let records = vec![
            String::from("b.mov"),
            String::from("A.MOV"),
            String::from("C.mov"),
        ];
        assert_eq!(
            expand(b"*.mov", &records),
            vec![
                String::from("A.MOV"),
                String::from("b.mov"),
                String::from("C.mov"),
            ]
        );
    }

    #[test]
    fn missing_and_malformed_sources_error() {
        let empty = MapSource::names(&[]);
        assert_eq!(
            resolve(&antics_default_pack::tables(), &empty),
            Err(Error::InvalidTables)
        );

        let short = MapSource::new(&[("FILES.VIN", manifest_payload(&["intro.scr"]))]);
        assert_eq!(
            resolve(&Tables::default(), &short),
            Err(Error::Asset(antics_assets::Error::InvalidFormat))
        );

        let malformed = MapSource::new(&[("FILES.VIN", b"intro.scr\n".to_vec())]);
        assert_eq!(
            resolve(&Tables::default(), &malformed),
            Err(Error::Asset(antics_assets::Error::InvalidFormat))
        );

        let mut tables = Tables::default();
        let broken = FileNames {
            palette: Some(String::from("P")),
            ..FileNames::default()
        };
        tables.set_section(TAG_FILE_NAMES, encode_file_names(&broken).unwrap());
        assert_eq!(resolve(&tables, &empty), Err(Error::InvalidTables));
    }
}
