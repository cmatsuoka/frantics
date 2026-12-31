#![cfg_attr(not(test), no_std)]
//!
//! Frantics runtime engine. Host-provided time and assets drive a director
//! that schedules scenes, TTM/ADS scripts, ambient effects, and sound.
//! Drawing goes exclusively through an indexed [`Framebuffer`] plus dirty
//! rectangles, so presenters never see script semantics and no platform I/O
//! happens here.

extern crate alloc;

pub mod ads;
pub mod ambient;
pub mod derive;
pub mod director;
pub mod dirty;
pub mod error;
pub mod framebuffer;
pub mod host;
pub mod names;
pub mod palette;
pub mod password;
pub mod render;
pub mod resource;
pub mod rng;
pub mod scene;
pub mod schedule;
pub mod settings;
pub mod sound;
pub mod stage;
pub mod time;
pub mod ttm;

pub use dirty::Rect;
pub use error::Error;
pub use framebuffer::Framebuffer;

#[cfg(test)]
#[path = "../../../test-support/corpus.rs"]
mod corpus;

#[cfg(test)]
#[path = "../../../test-support/visual.rs"]
mod visual;

#[cfg(test)]
#[path = "../../../test-support/grep_gate.rs"]
mod grep_gate;

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec;
    use alloc::vec::Vec;
    use antics_assets::archive::Archive;
    use antics_assets::bmp::{BitmapSet, Frame};
    use antics_assets::pal::Palette;
    use antics_assets::scr::Scr;

    #[test]
    fn corpus_is_located() {
        let map = corpus::read("RESOURCE.MAP");
        assert_eq!(map.len(), 1453);
    }

    #[test]
    fn framebuffer_tracks_clipped_dirty_rects() {
        let mut fb = Framebuffer::new(640, 480, palette::ZERO);
        assert_eq!(fb.pixels.len(), 640 * 480);
        fb.mark_dirty(Rect::new(-4, 10, 10, 5));
        assert_eq!(fb.dirty, vec![Rect::new(0, 10, 6, 5)]);
        fb.mark_dirty(Rect::new(6, 12, 4, 4));
        assert_eq!(fb.dirty, vec![Rect::new(0, 10, 10, 6)]);
        fb.mark_dirty(Rect::new(640, 0, 1, 1));
        assert_eq!(fb.dirty.len(), 1);
        fb.dirty_clear();
        assert!(fb.dirty.is_empty());
    }

    #[test]
    fn visual_dump_harness_writes_deterministic_bmp() {
        let mut palette = palette::ZERO;
        palette[1] = [255, 0, 0];
        palette[2] = [0, 255, 0];
        palette[3] = [0, 0, 255];
        let pixels = vec![0, 1, 2, 3, 3, 2, 1, 0, 1, 1, 2, 2];
        let image = visual::Image {
            width: 4,
            height: 3,
            pixels: &pixels,
            palette: &palette,
        };
        let bmp = visual::encode_bmp(&image).unwrap();
        assert_eq!(&bmp[..2], b"BM");
        assert_eq!(bmp.len(), 14 + 40 + 16 * 4 + 12);
        assert_eq!(visual::encode_bmp(&image).unwrap(), bmp);
        let path = visual::write_bmp("m0", "harness-smoke", &image).unwrap();
        assert_eq!(visual::read(&path).unwrap(), bmp);
        let ppm = visual::write_ppm("m0", "harness-smoke", &image).unwrap();
        assert_eq!(
            visual::read(&ppm).unwrap(),
            visual::encode_ppm(&image).unwrap()
        );
    }

    fn load_archive() -> Archive {
        let map = corpus::read("RESOURCE.MAP");
        let data = corpus::read("RESOURCE.001");
        Archive::parse(&map, &data).unwrap()
    }

    struct CorpusSource<'a>(&'a Archive);

    impl host::AssetSource for CorpusSource<'_> {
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

    fn opaque_bbox(frame: &Frame, x: i32, y: i32) -> Rect {
        let mut x0 = i32::MAX;
        let mut y0 = i32::MAX;
        let mut x1 = i32::MIN;
        let mut y1 = i32::MIN;
        for sy in 0..frame.height as i32 {
            for sx in 0..frame.width as i32 {
                if frame.pixels[(sy * frame.width as i32 + sx) as usize] == 0 {
                    continue;
                }
                let px = x + sx;
                let py = y + sy;
                if px < 0 || py < 0 || px >= 640 || py >= 480 {
                    continue;
                }
                x0 = x0.min(px);
                y0 = y0.min(py);
                x1 = x1.max(px);
                y1 = y1.max(py);
            }
        }
        Rect::new(x0, y0, x1 - x0 + 1, y1 - y0 + 1)
    }

    #[test]
    fn m2_composed_scene_visual_gate() {
        let archive = load_archive();
        let source = CorpusSource(&archive);
        let palette = resource::load_palette(&source, "JOHNCAST.PAL").unwrap();
        let mut render = render::Render::new(640, 480);
        let mut framebuffer = Framebuffer::new(640, 480, palette);

        let night = resource::load_scene(&source, "NIGHT.SCR").unwrap();
        scene::compose_backdrop(&mut render, &mut framebuffer, &night).unwrap();
        render.flush(&render::DEFAULT_FLUSH_ORDER, &mut framebuffer);
        let image = visual::Image {
            width: 640,
            height: 480,
            pixels: &framebuffer.pixels,
            palette: &framebuffer.palette,
        };
        let path = visual::write_bmp("m2", "night-backdrop", &image).unwrap();
        assert_eq!(
            visual::read(&path).unwrap(),
            visual::encode_bmp(&image).unwrap()
        );
        visual::write_ppm("m2", "night-backdrop", &image).unwrap();
        assert!(framebuffer.pixels.iter().all(|&pixel| pixel < 16));
        assert_eq!(framebuffer.dirty, vec![Rect::new(0, 0, 640, 480)]);

        let office = resource::load_scene(&source, "JOFFICE.SCR").unwrap();
        scene::compose_backdrop(&mut render, &mut framebuffer, &office).unwrap();
        render.flush(&render::DEFAULT_FLUSH_ORDER, &mut framebuffer);
        let image = visual::Image {
            width: 640,
            height: 480,
            pixels: &framebuffer.pixels,
            palette: &framebuffer.palette,
        };
        visual::write_bmp("m2", "office-backdrop-350", &image).unwrap();
        visual::write_ppm("m2", "office-backdrop-350", &image).unwrap();
        assert!(framebuffer.pixels[350 * 640..]
            .iter()
            .all(|&pixel| pixel == 0));

        let set = resource::load_bitmap(&source, "MJJOG2.BMP").unwrap();
        scene::compose_backdrop(&mut render, &mut framebuffer, &night).unwrap();
        framebuffer.dirty_clear();
        for (index, frame) in set.frames.iter().take(6).enumerate() {
            let x = 40 + index as i32 * 70;
            let y = 120 + index as i32 * 20;
            let rect = scene::compose_sprite(
                &mut render,
                &mut framebuffer,
                frame,
                x,
                y,
                render::BlitFlags::default(),
            )
            .unwrap()
            .unwrap();
            assert_eq!(rect, opaque_bbox(frame, x, y));
            assert!(!rect.is_empty());
            assert!(rect.x >= x && rect.y >= y);
            assert!(rect.right() <= x + frame.width as i32);
            assert!(rect.bottom() <= y + frame.height as i32);
            assert!(rect.right() <= 640 && rect.bottom() <= 480);
        }
        render.flush(&render::DEFAULT_FLUSH_ORDER, &mut framebuffer);
        let image = visual::Image {
            width: 640,
            height: 480,
            pixels: &framebuffer.pixels,
            palette: &framebuffer.palette,
        };
        let path = visual::write_bmp("m2", "night-mjjog2-frames", &image).unwrap();
        assert_eq!(
            visual::read(&path).unwrap(),
            visual::encode_bmp(&image).unwrap()
        );
        visual::write_ppm("m2", "night-mjjog2-frames", &image).unwrap();
        assert!(!framebuffer.dirty.is_empty());
    }

    fn dump_scr(archive: &Archive, palette: &[[u8; 3]; 16], name: &str, wide: bool) {
        let record = archive.get(name).unwrap();
        let scr = Scr::parse(&record.payload).unwrap();
        let stem = name.trim_end_matches(".SCR");
        let image = visual::Image {
            width: scr.width as u32,
            height: scr.height as u32,
            pixels: &scr.pixels,
            palette,
        };
        let bmp = visual::encode_bmp(&image).unwrap();
        let path = visual::write_bmp("m1a", stem, &image).unwrap();
        assert_eq!(visual::read(&path).unwrap(), bmp);
        visual::write_ppm("m1a", stem, &image).unwrap();
        if wide && scr.height < 480 {
            let width = scr.width as usize;
            let mut canvas = Vec::with_capacity(width * 480);
            canvas.extend_from_slice(&scr.pixels);
            canvas.resize(width * 480, 0);
            let composed = visual::Image {
                width: scr.width as u32,
                height: 480,
                pixels: &canvas,
                palette,
            };
            visual::write_bmp("m1a", &alloc::format!("{stem}_480"), &composed).unwrap();
            visual::write_ppm("m1a", &alloc::format!("{stem}_480"), &composed).unwrap();
        }
    }

    #[test]
    fn bitmap_visual_gate() {
        let archive = load_archive();
        let pal_record = archive.get("JOHNCAST.PAL").unwrap();
        let palette = Palette::parse(&pal_record.payload).unwrap().rgb16();
        for name in ["TRUNK.BMP", "BACKGRND.BMP", "MJJOG2.BMP"] {
            let record = archive.get(name).unwrap();
            let set = BitmapSet::parse(&record.payload).unwrap();
            let stem = name.trim_end_matches(".BMP").to_ascii_lowercase();
            for (index, frame) in set.frames.iter().take(6).enumerate() {
                let image = visual::Image {
                    width: frame.width as u32,
                    height: frame.height as u32,
                    pixels: &frame.pixels,
                    palette: &palette,
                };
                let label = alloc::format!("{stem}-frame{index}");
                let bmp = visual::write_bmp("m1b", &label, &image).unwrap();
                assert_eq!(
                    visual::read(&bmp).unwrap(),
                    visual::encode_bmp(&image).unwrap()
                );
                visual::write_ppm("m1b", &label, &image).unwrap();
            }
        }
        let record = archive.get("MJJOG2.BMP").unwrap();
        let set = BitmapSet::parse(&record.payload).unwrap();
        assert_eq!(set.frames.len(), 24);
        for (index, frame) in set.frames.iter().take(6).enumerate() {
            let name = alloc::format!("mjjog2-frame{index}");
            let image = visual::Image {
                width: frame.width as u32,
                height: frame.height as u32,
                pixels: &frame.pixels,
                palette: &palette,
            };
            visual::write_bmp("m1b", &name, &image).unwrap();
            visual::write_ppm("m1b", &name, &image).unwrap();
        }
        let mut indices = [false; 16];
        for pixel in &set.frames[0].pixels {
            indices[*pixel as usize] = true;
        }
        assert!(indices.iter().filter(|&&used| used).count() > 1);
    }

    #[test]
    fn m1a_background_visual_gate() {
        let archive = load_archive();
        let pal_record = archive.get("JOHNCAST.PAL").unwrap();
        let pal = Palette::parse(&pal_record.payload).unwrap();
        let palette = pal.rgb16();
        for name in [
            "NIGHT.SCR",
            "OCEAN00.SCR",
            "OCEAN01.SCR",
            "OCEAN02.SCR",
            "INTRO.SCR",
            "JOFFICE.SCR",
            "ISLAND2.SCR",
            "ISLETEMP.SCR",
            "THEEND.SCR",
        ] {
            dump_scr(&archive, &palette, name, true);
        }
        let night = Scr::parse(&archive.get("NIGHT.SCR").unwrap().payload).unwrap();
        assert_eq!((night.width, night.height), (640, 480));
        let office = Scr::parse(&archive.get("JOFFICE.SCR").unwrap().payload).unwrap();
        assert_eq!((office.width, office.height), (640, 350));
        let mut indices = [false; 16];
        for &pixel in &night.pixels {
            indices[pixel as usize] = true;
        }
        assert!(indices.iter().filter(|&&used| used).count() > 1);
    }
}
