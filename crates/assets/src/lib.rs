//! `antics-assets` — archive, format, codec, and editing library.
//!
//! All byte-level parsing/encoding lives here (`no_std` + `alloc`, no
//! external crates) so the runtime, editor, and wasm host share one
//! implementation of the archive and asset formats.

#![cfg_attr(not(test), no_std)]

extern crate alloc;

pub mod ads;
pub mod archive;
pub mod bmp;
pub mod chunk;
pub mod error;
pub mod ini;
pub mod lzw;
pub mod ne;
pub mod pal;
pub mod scr;
pub mod store;
pub mod ttm;
pub mod vin;
pub mod wave;

pub use error::Error;

#[cfg(test)]
#[path = "../../../test-support/corpus.rs"]
mod corpus;

#[cfg(test)]
mod tests {
    use super::corpus;

    use crate::ads::Ads;
    use crate::archive::Archive;
    use crate::bmp::{BitmapSet, OVERLAY_RECORDS};
    use crate::chunk::{self, Chunk};
    use crate::ini::{self, Ini};
    use crate::vin;
    use crate::ne;
    use crate::wave;
    use crate::lzw;
    use crate::Error;
    use crate::pal::Palette;
    use crate::scr::Scr;
    use crate::ttm::Ttm;

    fn corpus_archive() -> (Archive, Vec<u8>, Vec<u8>) {
        let map = corpus::read("RESOURCE.MAP");
        let data = corpus::read("RESOURCE.001");
        let archive = Archive::parse(&map, &data).unwrap();
        (archive, map, data)
    }

    fn collect_streams(chunks: &[Chunk], streams: &mut Vec<Vec<u8>>) {
        for chunk in chunks {
            if chunk.container {
                let children = chunk.children().unwrap();
                collect_streams(&children, streams);
            } else if &chunk.tag == b"BIN:" || &chunk.tag == b"VGA:" || &chunk.tag == b"SCR:" {
                streams.push(chunk.data.clone());
            }
        }
    }

    #[test]
    fn corpus_is_located() {
        let map = corpus::read("RESOURCE.MAP");
        assert_eq!(&map[..4], &[0x00, 0x01, 0x05, 0x07]);
        let data = corpus::read("RESOURCE.001");
        assert_eq!(data.len(), 1_175_278);
    }

    #[test]
    fn archive_repack_is_byte_identical() {
        let (archive, map, data) = corpus_archive();
        assert_eq!(archive.records.len(), 179);
        let (new_map, new_data) = archive.encode().unwrap();
        assert_eq!(new_map, map);
        assert_eq!(new_data, data);
        assert!(archive.get("johncast.pal").is_some());
        assert!(archive.get("NIGHT.SCR").is_some());
    }

    #[test]
    fn lzw_corpus_decodes_and_reencodes_byte_identical() {
        let (archive, _, _) = corpus_archive();
        let mut streams = Vec::new();
        for record in &archive.records {
            if !record.name.ends_with(".BMP")
                && !record.name.ends_with(".SCR")
                && !record.name.ends_with(".ADS")
            {
                continue;
            }
            let chunks = chunk::parse(&record.payload).unwrap();
            collect_streams(&chunks, &mut streams);
        }
        assert_eq!(streams.len(), 138);
        for stream in &streams {
            let decoded = lzw::decode_stream(stream).unwrap();
            let encoded = lzw::encode_stream(&decoded);
            assert_eq!(&encoded, stream);
            assert_eq!(lzw::decode_stream(&encoded).unwrap(), decoded);
        }
    }

    #[test]
    fn bmp_corpus_parses_all_records() {
        let (archive, _, _) = corpus_archive();
        let mut count = 0;
        for record in &archive.records {
            if !record.name.ends_with(".BMP") {
                continue;
            }
            let set = BitmapSet::parse(&record.payload).unwrap();
            assert!(!set.frames.is_empty());
            for frame in &set.frames {
                assert!(frame.width % 2 == 0);
                assert!(frame.pixels.iter().all(|&pixel| pixel < 16));
            }
            let has_overlay = OVERLAY_RECORDS.contains(&record.name.as_str());
            assert_eq!(set.overlay.is_some(), has_overlay);
            count += 1;
        }
        assert_eq!(count, 116);
    }

    #[test]
    fn ini_corpus_reads_shipped_values() {
        let text = corpus::read("SCRANTIC.INI");
        let ini = ini::parse(&text).unwrap();
        assert_eq!(ini.source_dir.as_deref(), Some(b"C:\\".as_slice()));
        assert_eq!(ini.background, Some(1));
        assert_eq!(ini.clouds, Some(1));
        assert_eq!(ini.waves, Some(1));
        assert_eq!(ini.sounds, Some(1));
        assert_eq!(ini.password.as_deref(), Some(b"".as_slice()));
        assert_eq!(ini.num_days, Some(1));
        assert_eq!(ini.introduction, Some(1));
        assert_eq!(ini.current_year, Some(2021));
        assert_eq!(ini.current_month, Some(5));
        assert_eq!(ini.current_day, Some(10));
        assert_eq!(ini.start_time, Some(900));
    }

    #[test]
    fn ini_missing_keys_leave_defaults_and_parse_integers() {
        let text = b"[ScreenSaver.ScreenAntics]\r\nStartTime= 0300\r\nSounds=-2junk\r\n; comment\r\n\r\n";
        let ini = ini::parse(text).unwrap();
        assert_eq!(ini.background, None);
        assert_eq!(ini.start_time, Some(300));
        assert_eq!(ini.sounds, Some(-2));
        let other = ini::parse(b"[SomeOther]\r\nBackground=0\r\n").unwrap();
        assert_eq!(other, Ini::default());
        // Unterminated section headers never activate the known section.
        assert_eq!(ini::parse(b"[Oops\r\nBackground=0\r\n").unwrap(), Ini::default());
    }

    #[test]
    fn ini_integers_saturate_instead_of_wrapping() {
        let text = b"[ScreenSaver.ScreenAntics]\r\n\
            Background=2147483648\r\n\
            Clouds=-2147483648\r\n\
            Waves=99999999999\r\n\
            Sounds=-99999999999\r\n\
            NumDays=-2147483647\r\n";
        let ini = ini::parse(text).unwrap();
        assert_eq!(ini.background, Some(i32::MAX));
        assert_eq!(ini.clouds, Some(i32::MIN));
        assert_eq!(ini.waves, Some(i32::MAX));
        assert_eq!(ini.sounds, Some(i32::MIN));
        assert_eq!(ini.num_days, Some(-2147483647));
    }

    #[test]
    fn ini_strings_keep_raw_bytes_and_truncate_by_length() {
        let long = b"X".repeat(100);
        let mut text = b"[ScreenSaver.ScreenAntics]\r\nSourceDir=".to_vec();
        text.extend_from_slice(&long);
        text.extend_from_slice(b"\r\n");
        let ini = ini::parse(&text).unwrap();
        assert_eq!(
            ini.source_dir.as_deref().unwrap().len(),
            ini::SOURCE_DIR_MAX - 1
        );
        assert_eq!(
            ini.source_dir.as_deref().unwrap(),
            &long[..ini::SOURCE_DIR_MAX - 1]
        );

        // ANSI-codepage bytes survive unchanged (lossy conversion would yield U+FFFD).
        let ini = ini::parse(b"[ScreenSaver.ScreenAntics]\r\nPassword=caf\xe9\r\n").unwrap();
        assert_eq!(ini.password.as_deref(), Some(b"caf\xe9".as_slice()));

        // Truncation mid-UTF-8-sequence keeps the raw prefix bytes as-is.
        let mut value = vec![b'x'; ini::PASSWORD_MAX - 2];
        value.extend_from_slice("世".as_bytes()); // 3-byte sequence, cut after 1 byte
        let mut text = b"[ScreenSaver.ScreenAntics]\r\nPassword=".to_vec();
        text.extend_from_slice(&value);
        text.extend_from_slice(b"\r\n");
        let ini = ini::parse(&text).unwrap();
        let password = ini.password.as_deref().unwrap();
        let mut expected = vec![b'x'; ini::PASSWORD_MAX - 2];
        expected.push("世".as_bytes()[0]);
        assert_eq!(password, &expected);
    }

    #[test]
    fn ini_keys_match_case_insensitively() {
        let text = b"[ScreenSaver.ScreenAntics]\r\nstarttime=900\r\nSOUNDS=0\r\nsourceDir=C:\\\r\n";
        let ini = ini::parse(text).unwrap();
        assert_eq!(ini.start_time, Some(900));
        assert_eq!(ini.sounds, Some(0));
        assert_eq!(ini.source_dir.as_deref(), Some(b"C:\\".as_slice()));
    }

    #[test]
    fn ini_blanks_around_equals_are_stripped() {
        let text = b"[ScreenSaver.ScreenAntics]\r\nStartTime \t= 900\r\n";
        let ini = ini::parse(text).unwrap();
        assert_eq!(ini.start_time, Some(900));
    }

    #[test]
    fn ini_unparseable_lines_are_skipped() {
        let text = b"[ScreenSaver.ScreenAntics]\r\nbroken\r\nStartTime=900\r\n";
        let ini = ini::parse(text).unwrap();
        assert_eq!(ini.start_time, Some(900));
        assert_eq!(ini.background, None);
    }

    #[test]
    fn ini_duplicate_keys_first_wins() {
        let text = b"[ScreenSaver.ScreenAntics]\r\nBackground=1\r\nBackground=0\r\n\
                    SourceDir=a\r\nSourceDir=b\r\n";
        let ini = ini::parse(text).unwrap();
        assert_eq!(ini.background, Some(1));
        assert_eq!(ini.source_dir.as_deref(), Some(b"a".as_slice()));
    }

    #[test]
    fn ini_section_header_with_trailing_content_activates() {
        let text = b"[ScreenSaver.ScreenAntics] ; comment\r\nBackground=0\r\n";
        let ini = ini::parse(text).unwrap();
        assert_eq!(ini.background, Some(0));
    }

    #[test]
    fn ini_semicolon_inside_values_is_literal() {
        let ini = ini::parse(b"[ScreenSaver.ScreenAntics]\r\nPassword= ;secret\r\n").unwrap();
        assert_eq!(ini.password.as_deref(), Some(b";secret".as_slice()));
        let ini = ini::parse(b"[ScreenSaver.ScreenAntics]\r\nPassword=a;b\r\n").unwrap();
        assert_eq!(ini.password.as_deref(), Some(b"a;b".as_slice()));
    }

    #[test]
    fn ini_lines_split_on_lf_and_accept_unterminated_final_line() {
        let text = b"[ScreenSaver.ScreenAntics]\nStartTime=900\n\r\r\nBackground=1";
        let ini = ini::parse(text).unwrap();
        assert_eq!(ini.start_time, Some(900));
        assert_eq!(ini.background, Some(1));
        assert_eq!(ini::parse(b"").unwrap(), Ini::default());
        // An unterminated final line still loses one trailing '\r'.
        let text = b"[ScreenSaver.ScreenAntics]\nSourceDir=C:\\castaway\r";
        let ini = ini::parse(text).unwrap();
        assert_eq!(ini.source_dir.as_deref(), Some(b"C:\\castaway".as_slice()));
    }

    #[test]
    fn vin_corpus_lists_the_shipped_patterns() {
        let (archive, _, _) = corpus_archive();
        let record = archive.get("FILES.VIN").unwrap();
        let lines = vin::parse(&record.payload).unwrap();
        let expected = [
            b"intro.scr" as &[u8],
            b"johncast.pal",
            b"johnwalk.bmp",
            b"ocean*.scr",
            b"night*.scr",
            b"backgrnd.bmp",
            b"clouds.bmp",
            b"holiday.bmp",
            b"*.ads",
        ];
        assert_eq!(lines, expected.to_vec());
        assert!(vin::matches(&lines[3], b"OCEAN02.SCR"));
        assert!(vin::matches(&lines[8], b"FISHING.ADS"));
        assert!(vin::matches(&lines[0], b"intro.scr"));
        assert!(!vin::matches(&lines[0], b"johncast.pal"));
    }

    #[test]
    fn wave_reader_parses_pcm_layout() {
        let riff = synthetic_pcm_wave(&[12, 34, 56, 78, 90]);
        let wave = wave::parse(&riff).unwrap();
        assert!(wave::is_pcm(&wave));
        assert_eq!((wave.format_tag, wave.channels, wave.sample_rate), (1, 1, 11025));
        assert_eq!(wave.bits_per_sample, 8);
        assert_eq!(wave.data, vec![12, 34, 56, 78, 90]);
        assert_eq!(
            wave::parse(b"RIFX....").err(),
            Some(Error::InvalidMagic)
        );
        let bytes = b"RIFF".to_vec();
        let mut no_fmt = bytes.clone();
        no_fmt.extend_from_slice(&8u32.to_le_bytes());
        no_fmt.extend_from_slice(b"WAVE");
        assert!(wave::parse(&no_fmt).is_err());
        // Truncated after the full layout still yields a parsed header.
        let truncated = &riff[..riff.len() - 2];
        assert!(wave::parse(truncated).is_ok());
    }

    fn synthetic_pcm_wave(samples: &[u8]) -> Vec<u8> {
        let mut fmt = b"fmt ".to_vec();
        fmt.extend_from_slice(&16u32.to_le_bytes());
        fmt.extend_from_slice(&1u16.to_le_bytes());
        fmt.extend_from_slice(&1u16.to_le_bytes());
        fmt.extend_from_slice(&11025u32.to_le_bytes());
        fmt.extend_from_slice(&11025u32.to_le_bytes());
        fmt.extend_from_slice(&1u16.to_le_bytes());
        fmt.extend_from_slice(&8u16.to_le_bytes());
        let mut data = b"data".to_vec();
        data.extend_from_slice(&(samples.len() as u32).to_le_bytes());
        data.extend_from_slice(samples);
        let body_len = 12 + fmt.len() + data.len();
        let mut bytes = Vec::with_capacity(8 + body_len);
        bytes.extend_from_slice(b"RIFF");
        bytes.extend_from_slice(&(body_len as u32).to_le_bytes());
        bytes.extend_from_slice(b"WAVE");
        bytes.extend_from_slice(&fmt);
        bytes.extend_from_slice(&data);
        bytes
    }

    #[test]
    fn ne_corpus_extracts_the_shipped_waves() {
        let image = corpus::read("SCRANTIC.EXE");
        let resources = ne::parse(&image).unwrap();
        // The shipped image spells its own module name SCRNATIC.
        assert_eq!(resources.module_name, b"SCRNATIC".to_vec());
        assert_eq!(resources.names.len(), 27);
        assert_eq!(resources.waves.len(), 23);
        let mut seen = Vec::new();
        for wave in &resources.waves {
            // Directory ordinals map to names alphabetically; validate the
            // name itself against the shipped WAVESFX set (11/13 absent).
            assert_eq!(&wave.name[..7], b"WAVESFX");
            let number: usize = std::str::from_utf8(&wave.name[7..])
                .unwrap()
                .parse()
                .unwrap();
            assert!(1 <= number && number <= 25 && number != 11 && number != 13);
            assert!(seen.iter().all(|&n: &usize| n != number));
            seen.push(number);
            assert!(wave::is_pcm(&wave.wave));
            assert_eq!((wave.wave.channels, wave.wave.sample_rate), (1, 11025));
            assert_eq!(wave.wave.bits_per_sample, 8);
            assert!(!wave.wave.data.is_empty());
        }
        // Spec inventory: 23 records with dense ordinals 1..=23.
        let mut ordinals: Vec<u16> = resources.waves.iter().map(|w| w.ordinal).collect();
        ordinals.sort_unstable();
        assert_eq!(ordinals, (1..=23u16).collect::<Vec<u16>>());
    }

    #[test]
    fn ads_corpus_walks_all_records() {
        let (archive, _, _) = corpus_archive();
        let mut records = 0;
        let mut sequences = 0usize;
        for record in &archive.records {
            if !record.name.ends_with(".ADS") {
                continue;
            }
            let ads = Ads::parse(&record.payload).unwrap();
            assert_eq!(ads.head, 1);
            assert!(ads.sequences.len() <= 80);
            assert_eq!(ads.tags.len(), ads.sequences.len());
            // TAG list order equals sequence order; a sequence whose label
            // id differs from 1 opens with that slot word, an id-1 sequence
            // starts directly on opcode.
            for (k, (id, _)) in ads.tags.iter().enumerate() {
                if *id != 1 {
                    assert_eq!(ads.sequences[k][0].word0, *id);
                } else {
                    assert_ne!(ads.sequences[k][0].word0, 1);
                }
            }
            sequences += ads.sequences.len();
            records += 1;
        }
        assert_eq!(records, 10);
        assert_eq!(sequences, 66);
    }

    #[test]
    fn ttm_corpus_walks_all_scripts() {
        let (archive, _, _) = corpus_archive();
        let mut files = 0;
        let mut labels = 0usize;
        for record in &archive.records {
            if !record.name.ends_with(".TTM") {
                continue;
            }
            let ttm = Ttm::parse(&record.payload).unwrap();
            assert_eq!(ttm.pages.len(), ttm.page_count as usize);
            labels += ttm.labels.len();
            files += 1;
        }
        assert_eq!(files, 41);
        assert_eq!(labels, 616);
    }

    #[test]
    fn ttm_fishwalk_first_page_decodes_per_the_worked_example() {
        let (archive, _, _) = corpus_archive();
        let record = archive.get("FISHWALK.TTM").unwrap();
        let ttm = Ttm::parse(&record.payload).unwrap();
        assert_eq!(ttm.page_count, 23);
        let page = &ttm.pages[0];
        let opcodes: Vec<u16> = page
            .records
            .iter()
            .map(|record| match record {
                crate::ttm::TtmRecord::Words { opcode, .. } => *opcode,
                crate::ttm::TtmRecord::Array { opcode, .. } => *opcode,
                crate::ttm::TtmRecord::String { opcode, .. } => *opcode,
            })
            .collect();
        assert_eq!(opcodes, vec![0xC801, 0x4E00, 0x1061, 0xF05F, 0xF01F]);
        let strings: Vec<Vec<u8>> = page
            .records
            .iter()
            .filter_map(|record| match record {
                crate::ttm::TtmRecord::String { text, .. } => Some(text.clone()),
                _ => None,
            })
            .collect();
        assert_eq!(
            strings,
            vec![
                b"JOHNCAST.PAL".to_vec(),
                b"ISLETEMP.SCR".to_vec(),
            ]
        );
        let second = &ttm.pages[1];
        assert!(page.records.len() == 5);
        assert!(second.records.len() >= 10);
    }

    #[test]
    fn scr_corpus_parses_all_ten() {
        let (archive, _, _) = corpus_archive();
        let mut count = 0;
        for record in &archive.records {
            if !record.name.ends_with(".SCR") {
                continue;
            }
            let scr = Scr::parse(&record.payload).unwrap();
            assert_eq!(scr.width, 640);
            assert!(scr.height == 480 || scr.height == 350);
            assert_eq!(scr.pixels.len(), scr.width as usize * scr.height as usize);
            assert!(scr.pixels.iter().all(|&pixel| pixel < 16));
            assert_eq!(scr.encode().unwrap(), record.payload);
            count += 1;
        }
        assert_eq!(count, 10);
    }

    #[test]
    fn pal_corpus_round_trips() {
        let (archive, _, _) = corpus_archive();
        let record = archive.get("JOHNCAST.PAL").unwrap();
        let palette = Palette::parse(&record.payload).unwrap();
        assert_eq!(palette.encode(), record.payload);
        assert_eq!(palette.entries[0], [42, 0, 42]);
        assert_eq!(palette.rgb16()[0], [168, 0, 168]);
        assert_eq!(palette.rgb16()[3], [0, 168, 168]);
        assert_eq!(palette.entries[5], [0, 0, 0]);
    }
}
