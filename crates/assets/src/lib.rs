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

    use crate::archive::Archive;
    use crate::bmp::{BitmapSet, OVERLAY_RECORDS};
    use crate::chunk::{self, Chunk};
    use crate::lzw;
    use crate::pal::Palette;
    use crate::scr::Scr;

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
