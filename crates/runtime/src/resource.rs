use alloc::string::String;
use alloc::vec::Vec;

use antics_assets::bmp::BitmapSet;
use antics_assets::pal::Palette as AssetPalette;
use antics_assets::scr::Scr;

use crate::error::Error;
use crate::host::AssetSource;
use crate::palette::Palette;

pub const SCENE_WIDTH: u16 = 640;
pub const SCENE_HEIGHT: u16 = 480;
pub const BACKDROP_HEIGHT: u16 = 350;

pub fn is_supported_scene(scr: &Scr) -> bool {
    scr.width == SCENE_WIDTH && (scr.height == SCENE_HEIGHT || scr.height == BACKDROP_HEIGHT)
}

pub fn load_palette(source: &dyn AssetSource, name: &str) -> Result<Palette, Error> {
    let payload = source.load(name).ok_or(Error::NotFound)?;
    Ok(AssetPalette::parse(payload)?.rgb16())
}

pub fn load_scene(source: &dyn AssetSource, name: &str) -> Result<Scr, Error> {
    let payload = source.load(name).ok_or(Error::NotFound)?;
    let scr = Scr::parse(payload)?;
    if !is_supported_scene(&scr) {
        return Err(Error::Unsupported);
    }
    Ok(scr)
}

pub fn load_bitmap(source: &dyn AssetSource, name: &str) -> Result<BitmapSet, Error> {
    let payload = source.load(name).ok_or(Error::NotFound)?;
    Ok(BitmapSet::parse(payload)?)
}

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
        if let Some((_, palette)) = self
            .palettes
            .iter()
            .find(|(key, _)| key.eq_ignore_ascii_case(name))
        {
            return Ok(*palette);
        }
        let palette = load_palette(source, name)?;
        self.palettes.push((String::from(name), palette));
        Ok(palette)
    }

    pub fn scene(&mut self, source: &dyn AssetSource, name: &str) -> Result<&Scr, Error> {
        if let Some(index) = self
            .scenes
            .iter()
            .position(|(key, _)| key.eq_ignore_ascii_case(name))
        {
            return Ok(&self.scenes[index].1);
        }
        let scr = load_scene(source, name)?;
        self.scenes.push((String::from(name), scr));
        let index = self.scenes.len() - 1;
        Ok(&self.scenes[index].1)
    }

    pub fn bitmap(&mut self, source: &dyn AssetSource, name: &str) -> Result<&BitmapSet, Error> {
        if let Some(index) = self
            .bitmaps
            .iter()
            .position(|(key, _)| key.eq_ignore_ascii_case(name))
        {
            return Ok(&self.bitmaps[index].1);
        }
        let set = load_bitmap(source, name)?;
        self.bitmaps.push((String::from(name), set));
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

    struct ArchiveSource<'a>(&'a Archive);

    impl AssetSource for ArchiveSource<'_> {
        fn load(&self, name: &str) -> Option<&[u8]> {
            self.0.get(name).map(|record| record.payload.as_slice())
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
}
