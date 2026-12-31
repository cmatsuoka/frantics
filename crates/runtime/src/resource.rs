//! Loading and caching of pack resources (palettes, scene bitmaps, and
//! animation frames) through a host-provided [`AssetSource`].

use alloc::string::String;
use alloc::vec::Vec;

use antics_assets::bmp::{self, BitmapSet};
use antics_assets::pal::Palette as AssetPalette;
use antics_assets::scr::Scr;

use crate::error::Error;
use crate::host::AssetSource;
use crate::palette::Palette;

pub const SCENE_WIDTH: u16 = 640;
pub const SCENE_HEIGHT: u16 = 480;
/// Height of backdrop-only scenes drawn behind a full-height foreground.
pub const BACKDROP_HEIGHT: u16 = 350;

/// True for the scene geometries the renderer can handle.
pub fn is_supported_scene(scr: &Scr) -> bool {
    scr.width == SCENE_WIDTH && (scr.height == SCENE_HEIGHT || scr.height == BACKDROP_HEIGHT)
}

fn normalize_name(name: &str) -> String {
    // Archive lookup uses the basename and uppercased ASCII names.
    let mut start = 0;
    for (index, &byte) in name.as_bytes().iter().enumerate() {
        if byte == b':' || byte == b'\\' || byte == b'/' {
            start = index + 1;
        }
    }
    name.get(start..)
        .unwrap_or(name)
        .chars()
        .map(|c| c.to_ascii_uppercase())
        .collect()
}

pub fn load_palette(source: &dyn AssetSource, name: &str) -> Result<Palette, Error> {
    let name = normalize_name(name);
    let payload = source.load(&name).ok_or(Error::NotFound)?;
    Ok(AssetPalette::parse(payload)?.rgb16())
}

pub fn load_scene(source: &dyn AssetSource, name: &str) -> Result<Scr, Error> {
    let name = normalize_name(name);
    let payload = source.load(&name).ok_or(Error::NotFound)?;
    let scr = Scr::parse(payload)?;
    if !is_supported_scene(&scr) {
        return Err(Error::Unsupported);
    }
    Ok(scr)
}

/// Reads a bitmap record's frame dimensions without decoding pixel data.
pub fn frame_dims(source: &dyn AssetSource, name: &str) -> Result<Vec<(u16, u16)>, Error> {
    let name = normalize_name(name);
    let payload = source.load(&name).ok_or(Error::NotFound)?;
    Ok(bmp::frame_dims(payload)?)
}

pub fn load_bitmap(source: &dyn AssetSource, name: &str) -> Result<BitmapSet, Error> {
    let name = normalize_name(name);
    let payload = source.load(&name).ok_or(Error::NotFound)?;
    Ok(BitmapSet::parse(payload)?)
}

/// Memoizes loaded resources by normalized name so repeated lookups reuse
/// decoded data instead of re-parsing.
#[derive(Clone, Debug, Default)]
pub struct ResourceCache {
    palettes: Vec<(String, Palette)>,
    scenes: Vec<(String, Scr)>,
    bitmaps: Vec<(String, BitmapSet)>,
}

impl ResourceCache {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn clear(&mut self) {
        self.palettes.clear();
        self.scenes.clear();
        self.bitmaps.clear();
    }

    pub fn palette(&mut self, source: &dyn AssetSource, name: &str) -> Result<Palette, Error> {
        let name = normalize_name(name);
        if let Some((_, palette)) = self.palettes.iter().find(|(key, _)| key == &name) {
            return Ok(*palette);
        }
        let palette = load_palette(source, &name)?;
        self.palettes.push((name, palette));
        Ok(palette)
    }

    pub fn scene(&mut self, source: &dyn AssetSource, name: &str) -> Result<&Scr, Error> {
        let name = normalize_name(name);
        if let Some(index) = self.scenes.iter().position(|(key, _)| key == &name) {
            return Ok(&self.scenes[index].1);
        }
        let scr = load_scene(source, &name)?;
        self.scenes.push((name, scr));
        let index = self.scenes.len() - 1;
        Ok(&self.scenes[index].1)
    }

    pub fn bitmap(&mut self, source: &dyn AssetSource, name: &str) -> Result<&BitmapSet, Error> {
        let name = normalize_name(name);
        if let Some(index) = self.bitmaps.iter().position(|(key, _)| key == &name) {
            return Ok(&self.bitmaps[index].1);
        }
        let set = load_bitmap(source, &name)?;
        self.bitmaps.push((name, set));
        let index = self.bitmaps.len() - 1;
        Ok(&self.bitmaps[index].1)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::corpus;
    use antics_assets::archive::Archive;
    use antics_assets::pal::Palette as AssetPalette;
    use core::cell::Cell;

    struct ArchiveSource<'a>(&'a Archive);

    impl AssetSource for ArchiveSource<'_> {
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

    fn archive() -> Archive {
        let map = corpus::read("RESOURCE.MAP");
        let data = corpus::read("RESOURCE.001");
        Archive::parse(&map, &data).unwrap()
    }

    #[test]
    fn loads_and_caches_the_shipped_assets() {
        let archive = archive();
        let source = ArchiveSource(&archive);
        let mut cache = ResourceCache::new();
        let palette = cache.palette(&source, "JOHNCAST.PAL").unwrap();
        assert_eq!(palette[0], [168, 0, 168]);
        assert_eq!(cache.palette(&source, "johncast.pal").unwrap(), palette);
        let scene = cache.scene(&source, "OCEAN00.SCR").unwrap();
        assert_eq!((scene.width, scene.height), (640, 480));
        let office = cache.scene(&source, "JOFFICE.SCR").unwrap();
        assert_eq!((office.width, office.height), (640, 350));
        let night = cache.scene(&source, "NIGHT.SCR").unwrap();
        assert_eq!((night.width, night.height), (640, 480));
        let bitmap = cache.bitmap(&source, "MJJOG2.BMP").unwrap();
        assert_eq!(bitmap.frames.len(), 24);
        assert!(cache.scene(&source, "MISSING.SCR").is_err());
    }

    struct BytesSource(Vec<(String, Vec<u8>)>);

    impl AssetSource for BytesSource {
        fn load(&self, name: &str) -> Option<&[u8]> {
            self.0
                .iter()
                .find(|(key, _)| key.eq_ignore_ascii_case(name))
                .map(|(_, bytes)| bytes.as_slice())
        }

        fn list(&self) -> Vec<String> {
            self.0.iter().map(|(key, _)| key.clone()).collect()
        }
    }

    #[test]
    fn rejects_unsupported_scene_dimensions() {
        let scr = Scr {
            width: 320,
            height: 400,
            pixels: alloc::vec![0; 320 * 400],
        };
        let source = BytesSource(alloc::vec![("ODD.SCR".to_string(), scr.encode().unwrap())]);
        assert_eq!(load_scene(&source, "ODD.SCR"), Err(Error::Unsupported));
    }

    #[test]
    fn palette_loader_parses_the_corpus_record() {
        let archive = archive();
        let source = ArchiveSource(&archive);
        let record = archive.get("JOHNCAST.PAL").unwrap();
        let expected = AssetPalette::parse(&record.payload).unwrap().rgb16();
        assert!(expected[3] == [0, 168, 168]);
        assert_eq!(load_palette(&source, "JOHNCAST.PAL").unwrap(), expected);
    }

    struct CountingSource {
        entries: Vec<(String, Vec<u8>)>,
        loads: Cell<usize>,
    }

    impl CountingSource {
        fn new(entries: Vec<(&str, Vec<u8>)>) -> Self {
            Self {
                entries: entries
                    .into_iter()
                    .map(|(name, bytes)| (String::from(name), bytes))
                    .collect(),
                loads: Cell::new(0),
            }
        }
    }

    impl AssetSource for CountingSource {
        fn load(&self, name: &str) -> Option<&[u8]> {
            let (_, bytes) = self.entries.iter().find(|(key, _)| key == name)?;
            self.loads.set(self.loads.get() + 1);
            Some(bytes.as_slice())
        }

        fn list(&self) -> Vec<String> {
            self.entries.iter().map(|(key, _)| key.clone()).collect()
        }
    }

    fn palette_bytes() -> Vec<u8> {
        let mut entries = [[0u8; 3]; 256];
        entries[0] = [63, 0, 1];
        AssetPalette { entries }.encode()
    }

    fn scene_bytes(width: u16, height: u16) -> Vec<u8> {
        Scr {
            width,
            height,
            pixels: alloc::vec![0; width as usize * height as usize],
        }
        .encode()
        .unwrap()
    }

    fn bitmap_bytes() -> Vec<u8> {
        use antics_assets::chunk::{self, Chunk};
        use antics_assets::lzw;
        let inf = Chunk::new(*b"INF:", false, alloc::vec![1, 0, 2, 0, 1, 0]);
        let bin = Chunk::new(*b"BIN:", false, lzw::encode_stream(&[0x12]));
        let top = [Chunk::new(*b"BMP:", true, chunk::encode(&[inf, bin]))];
        chunk::encode(&top)
    }

    #[test]
    fn normalizes_names_for_direct_loaders() {
        let palette = AssetPalette {
            entries: {
                let mut entries = [[0u8; 3]; 256];
                entries[0] = [63, 0, 1];
                entries
            },
        };
        let palette_source = CountingSource::new(alloc::vec![("JOHNCAST.PAL", palette_bytes())]);
        assert_eq!(
            load_palette(&palette_source, "C:\\SCRANTIC\\johncast.pal").unwrap(),
            palette.rgb16()
        );
        assert_eq!(palette_source.loads.get(), 1);

        let scene_source = CountingSource::new(alloc::vec![(
            "OCEAN00.SCR",
            scene_bytes(SCENE_WIDTH, SCENE_HEIGHT)
        )]);
        let scene = load_scene(&scene_source, "C:\\SCRANTIC\\ocean00.scr").unwrap();
        assert_eq!((scene.width, scene.height), (SCENE_WIDTH, SCENE_HEIGHT));
        assert_eq!(scene_source.loads.get(), 1);

        let bitmap_source = CountingSource::new(alloc::vec![("MJJOG2.BMP", bitmap_bytes())]);
        let bitmap = load_bitmap(&bitmap_source, "C:\\SCRANTIC\\mjjog2.bmp").unwrap();
        assert_eq!(bitmap.frames.len(), 1);
        assert_eq!(bitmap_source.loads.get(), 1);
    }

    #[test]
    fn normalizes_name_basenames_and_case() {
        assert_eq!(normalize_name("C:\\SCRANTIC\\foo.scr"), "FOO.SCR");
        assert_eq!(normalize_name("c:bar.pal"), "BAR.PAL");
        assert_eq!(normalize_name("dir\\sub\\Foo.Bmp"), "FOO.BMP");
        assert_eq!(normalize_name("dir/sub/Foo.Bmp"), "FOO.BMP");
        assert_eq!(normalize_name("foo.scr"), "FOO.SCR");
        assert_eq!(normalize_name(""), "");
        assert_eq!(normalize_name("C:\\SCRANTIC\\"), "");
    }

    #[test]
    fn cache_aliases_share_normalized_entries() {
        let source = CountingSource::new(alloc::vec![
            ("FOO.PAL", palette_bytes()),
            ("FOO.SCR", scene_bytes(SCENE_WIDTH, SCENE_HEIGHT)),
            ("FOO.BMP", bitmap_bytes()),
        ]);
        let mut cache = ResourceCache::new();
        let palette = cache.palette(&source, "C:\\SCRANTIC\\foo.pal").unwrap();
        assert_eq!(cache.palette(&source, "FOO.PAL").unwrap(), palette);
        let scene_ptr = cache.scene(&source, "C:\\SCRANTIC\\foo.scr").unwrap() as *const Scr;
        let alias_scene_ptr = cache.scene(&source, "foo.scr").unwrap() as *const Scr;
        assert_eq!(scene_ptr, alias_scene_ptr);
        let bitmap_ptr =
            cache.bitmap(&source, "C:\\SCRANTIC\\foo.bmp").unwrap() as *const BitmapSet;
        let alias_bitmap_ptr = cache.bitmap(&source, "FOO.BMP").unwrap() as *const BitmapSet;
        assert_eq!(bitmap_ptr, alias_bitmap_ptr);
        assert_eq!(source.loads.get(), 3);
    }

    #[test]
    fn forward_slash_paths_share_cache_entries() {
        let source = CountingSource::new(alloc::vec![
            ("FOO.PAL", palette_bytes()),
            ("FOO.SCR", scene_bytes(SCENE_WIDTH, SCENE_HEIGHT)),
            ("FOO.BMP", bitmap_bytes()),
        ]);
        let mut cache = ResourceCache::new();
        let palette = cache.palette(&source, "dir/foo.pal").unwrap();
        assert_eq!(cache.palette(&source, "dir\\foo.pal").unwrap(), palette);
        let slash_scene_ptr = cache.scene(&source, "dir/foo.scr").unwrap() as *const Scr;
        let backslash_scene_ptr = cache.scene(&source, "dir\\foo.scr").unwrap() as *const Scr;
        assert_eq!(slash_scene_ptr, backslash_scene_ptr);
        let slash_bitmap_ptr = cache.bitmap(&source, "dir/foo.bmp").unwrap() as *const BitmapSet;
        let backslash_bitmap_ptr =
            cache.bitmap(&source, "dir\\foo.bmp").unwrap() as *const BitmapSet;
        assert_eq!(slash_bitmap_ptr, backslash_bitmap_ptr);
        assert_eq!(source.loads.get(), 3);
    }
}
