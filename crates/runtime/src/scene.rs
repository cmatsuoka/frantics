//! High-level scene composition: blitting a backdrop scene and sprite frames
//! into the render buffers, with dirty tracking for presentation.

use antics_assets::bmp::Frame;
use antics_assets::scr::Scr;

use crate::dirty::Rect;
use crate::error::Error;
use crate::framebuffer::Framebuffer;
use crate::render::{
    blit_sprite, BlitFlags, BufferId, Clip, DrawOp, Render, SourceImage, MODE_PRESENT,
};

/// Copies a backdrop scene into the background buffer and presents it.
/// Backdrops are top-anchored: any rows below the scene height are cleared
/// to palette index 0. Returns the full dirty rectangle.
pub fn compose_backdrop(
    render: &mut Render,
    _framebuffer: &mut Framebuffer,
    scr: &Scr,
) -> Result<Rect, Error> {
    let width = render.buffers.width;
    let height = render.buffers.height;
    if !crate::resource::is_supported_scene(scr)
        || scr.width as i32 != width
        || scr.height as i32 > height
    {
        return Err(Error::Unsupported);
    }
    let scr_len = (scr.width as usize).checked_mul(scr.height as usize);
    let plane_len = usize::try_from(width)
        .ok()
        .and_then(|w| usize::try_from(height).ok().and_then(|h| w.checked_mul(h)));
    if scr_len != Some(scr.pixels.len())
        || plane_len != Some(render.buffers.get(BufferId::Background).len())
    {
        return Err(Error::InvalidInput);
    }
    let full = Rect::new(0, 0, width, height);
    let saved = render.clip;
    render.clip = Clip::full(width, height);
    let enqueued = render.enqueue(
        DrawOp {
            rect: full,
            source: BufferId::Shown,
            dest: BufferId::Compose,
            mode: MODE_PRESENT,
        },
        0,
    );
    render.clip = saved;
    enqueued?;
    let background = render.buffers.get_mut(BufferId::Background);
    crate::render::clear(background, 0);
    for y in 0..scr.height as usize {
        let dst = y * width as usize;
        let src = y * scr.width as usize;
        let row = &scr.pixels[src..src + scr.width as usize];
        background[dst..dst + width as usize].copy_from_slice(row);
    }
    render
        .buffers
        .copy(BufferId::Background, BufferId::Shown, full);
    Ok(full)
}

/// Blits one animation frame at (x, y) onto the shown buffer, honoring the
/// current clip window. Returns `Ok(None)` when the sprite falls entirely
/// outside the clip; otherwise the opaque bounding box that was drawn.
pub fn compose_sprite(
    render: &mut Render,
    _framebuffer: &mut Framebuffer,
    frame: &Frame,
    x: i32,
    y: i32,
    flags: BlitFlags,
) -> Result<Option<Rect>, Error> {
    let frame_width = usize::from(frame.width);
    let frame_height = usize::from(frame.height);
    if frame_width == 0
        || frame_height == 0
        || frame_width.checked_mul(frame_height) != Some(frame.pixels.len())
    {
        return Err(Error::InvalidInput);
    }
    let source = SourceImage {
        width: frame.width as i32,
        height: frame.height as i32,
        pixels: &frame.pixels,
    };
    let width = render.buffers.width;
    let height = render.buffers.height;
    let plane_len = usize::try_from(width)
        .ok()
        .and_then(|w| usize::try_from(height).ok().and_then(|h| w.checked_mul(h)));
    if width <= 0 || height <= 0 || plane_len != Some(render.buffers.get(BufferId::Shown).len()) {
        return Err(Error::InvalidInput);
    }
    let clip = render.clip;
    if clip
        .clamp(
            Rect::new(x, y, frame.width as i32, frame.height as i32),
            width,
            height,
        )
        .is_none()
    {
        return Ok(None);
    }
    if !render.queue.accepts(BufferId::Shown, BufferId::Compose, 0) {
        return Err(Error::BudgetExceeded);
    }
    let Some(rect) = blit_sprite(
        render.buffers.get_mut(BufferId::Shown),
        width,
        height,
        &clip,
        source,
        x,
        y,
        flags,
    ) else {
        return Ok(None);
    };
    render.enqueue(
        DrawOp {
            rect,
            source: BufferId::Shown,
            dest: BufferId::Compose,
            mode: MODE_PRESENT,
        },
        0,
    )?;
    Ok(Some(rect))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::corpus;
    use crate::host::AssetSource;
    use crate::palette::ZERO;
    use crate::resource::load_bitmap;
    use antics_assets::archive::Archive;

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

    fn scene(name: &str) -> Scr {
        let archive = archive();
        let source = ArchiveSource(&archive);
        crate::resource::load_scene(&source, name).unwrap()
    }

    fn bitmap(name: &str) -> antics_assets::bmp::BitmapSet {
        let archive = archive();
        let source = ArchiveSource(&archive);
        load_bitmap(&source, name).unwrap()
    }

    fn opaque_bbox(frame: &Frame, x: i32, y: i32, window: Option<Rect>) -> Rect {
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
                if let Some(w) = window {
                    if px < w.x || py < w.y || px >= w.right() || py >= w.bottom() {
                        continue;
                    }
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
    fn backdrop_is_top_anchored_and_low_rows_clear_to_index_zero() {
        let scr = scene("JOFFICE.SCR");
        let mut render = Render::new(640, 480);
        let mut framebuffer = Framebuffer::new(640, 480, ZERO);
        let rect = compose_backdrop(&mut render, &mut framebuffer, &scr).unwrap();
        render.flush(&crate::render::DEFAULT_FLUSH_ORDER, &mut framebuffer);
        assert_eq!(rect, Rect::new(0, 0, 640, 480));
        for y in 0..scr.height as usize {
            let start = y * 640;
            assert_eq!(
                &framebuffer.pixels[start..start + 640],
                &scr.pixels[start..start + 640]
            );
        }
        assert!(framebuffer.pixels[350 * 640..]
            .iter()
            .all(|&pixel| pixel == 0));
        assert_eq!(framebuffer.dirty, alloc::vec![Rect::new(0, 0, 640, 480)]);
    }

    #[test]
    fn full_height_backdrop_keeps_all_rows() {
        let scr = scene("NIGHT.SCR");
        let mut render = Render::new(640, 480);
        let mut framebuffer = Framebuffer::new(640, 480, ZERO);
        compose_backdrop(&mut render, &mut framebuffer, &scr).unwrap();
        render.flush(&crate::render::DEFAULT_FLUSH_ORDER, &mut framebuffer);
        assert_eq!(framebuffer.pixels, scr.pixels);
    }

    #[test]
    fn sprite_composition_marks_only_the_sprite_rect() {
        let backdrop = scene("NIGHT.SCR");
        let set = bitmap("MJJOG2.BMP");
        let frame = &set.frames[0];
        let mut render = Render::new(640, 480);
        let mut framebuffer = Framebuffer::new(640, 480, ZERO);
        compose_backdrop(&mut render, &mut framebuffer, &backdrop).unwrap();
        render.flush(&crate::render::DEFAULT_FLUSH_ORDER, &mut framebuffer);
        framebuffer.dirty_clear();
        let rect = compose_sprite(
            &mut render,
            &mut framebuffer,
            frame,
            50,
            60,
            BlitFlags::default(),
        )
        .unwrap()
        .unwrap();
        render.flush(&crate::render::DEFAULT_FLUSH_ORDER, &mut framebuffer);
        assert_eq!(rect, opaque_bbox(frame, 50, 60, None));
        let x8 = rect.x >> 3;
        let w8 = ((rect.x & 7) + rect.w + 7) >> 3;
        assert_eq!(
            framebuffer.dirty,
            alloc::vec![Rect::new(x8 << 3, rect.y, w8 << 3, rect.h)]
        );
        let mut checked_opaque = false;
        let mut checked_transparent = false;
        for sy in 0..frame.height as usize {
            for sx in 0..frame.width as usize {
                let source = frame.pixels[sy * frame.width as usize + sx];
                let dest =
                    framebuffer.pixels[(60 + sy as i32) as usize * 640 + (50 + sx as i32) as usize];
                if source != 0 {
                    assert_eq!(dest, source);
                    checked_opaque = true;
                } else {
                    assert_eq!(
                        dest,
                        backdrop.pixels
                            [(60 + sy as i32) as usize * 640 + (50 + sx as i32) as usize]
                    );
                    checked_transparent = true;
                }
            }
        }
        assert!(checked_opaque && checked_transparent);
    }

    #[test]
    fn sprite_respects_the_clip_window() {
        let backdrop = scene("NIGHT.SCR");
        let set = bitmap("MJJOG2.BMP");
        let frame = &set.frames[0];
        let mut render = Render::new(640, 480);
        render.clip = Clip::corners(0, 0, 99, 99);
        let mut framebuffer = Framebuffer::new(640, 480, ZERO);
        compose_backdrop(&mut render, &mut framebuffer, &backdrop).unwrap();
        let rect = compose_sprite(
            &mut render,
            &mut framebuffer,
            frame,
            60,
            60,
            BlitFlags::default(),
        )
        .unwrap()
        .unwrap();
        let expected = opaque_bbox(frame, 60, 60, Some(Rect::new(0, 0, 100, 100)));
        assert_eq!(rect, expected);
    }

    #[test]
    fn malformed_sprite_frame_is_rejected_without_mutating_state() {
        let mut render = Render::new(8, 8);
        let mut framebuffer = Framebuffer::new(8, 8, ZERO);
        let shown_before = render.buffers.get(BufferId::Shown).to_vec();
        let bad = Frame {
            width: 2,
            height: 2,
            pixels: alloc::vec![1, 2, 3],
        };
        assert_eq!(
            compose_sprite(
                &mut render,
                &mut framebuffer,
                &bad,
                0,
                0,
                BlitFlags::default()
            ),
            Err(Error::InvalidInput)
        );
        assert_eq!(render.buffers.get(BufferId::Shown), shown_before.as_slice());
        assert!(framebuffer.dirty.is_empty());
        assert_eq!(render.queue.pending(), 0);

        let empty = Frame {
            width: 0,
            height: 2,
            pixels: alloc::vec![],
        };
        assert_eq!(
            compose_sprite(
                &mut render,
                &mut framebuffer,
                &empty,
                0,
                0,
                BlitFlags::default()
            ),
            Err(Error::InvalidInput)
        );

        let valid = Frame {
            width: 2,
            height: 1,
            pixels: alloc::vec![1, 2],
        };
        assert_eq!(
            compose_sprite(
                &mut render,
                &mut framebuffer,
                &valid,
                0,
                0,
                BlitFlags::default()
            ),
            Ok(Some(Rect::new(0, 0, 2, 1)))
        );
    }

    #[test]
    fn unsupported_backdrop_dimensions_are_rejected() {
        let mut render = Render::new(640, 480);
        let mut framebuffer = Framebuffer::new(640, 480, ZERO);
        render.clip = Clip::corners(0, 0, 99, 99);
        let background_before = render.buffers.get(BufferId::Background).to_vec();
        for (width, height) in [(640u16, 100u16), (640, 400), (320, 400)] {
            let scr = Scr {
                width,
                height,
                pixels: alloc::vec![3; width as usize * height as usize],
            };
            assert_eq!(
                compose_backdrop(&mut render, &mut framebuffer, &scr),
                Err(Error::Unsupported)
            );
        }
        assert_eq!(render.clip, Clip::corners(0, 0, 99, 99));
        assert_eq!(
            render.buffers.get(BufferId::Background),
            background_before.as_slice()
        );
        assert_eq!(render.queue.pending(), 0);
        assert!(framebuffer.dirty.is_empty());
        assert!(framebuffer.pixels.iter().all(|&pixel| pixel == 0));
    }

    #[test]
    fn malformed_backdrop_pixels_are_rejected_without_mutating_state() {
        let mut render = Render::new(640, 480);
        let mut framebuffer = Framebuffer::new(640, 480, ZERO);
        render.clip = Clip::corners(0, 0, 99, 99);
        let background_before = render.buffers.get(BufferId::Background).to_vec();
        let shown_before = render.buffers.get(BufferId::Shown).to_vec();
        let short = Scr {
            width: 640,
            height: 480,
            pixels: alloc::vec![5; 640 * 480 - 1],
        };
        assert_eq!(
            compose_backdrop(&mut render, &mut framebuffer, &short),
            Err(Error::InvalidInput)
        );
        let long = Scr {
            width: 640,
            height: 480,
            pixels: alloc::vec![5; 640 * 480 + 7],
        };
        assert_eq!(
            compose_backdrop(&mut render, &mut framebuffer, &long),
            Err(Error::InvalidInput)
        );
        assert_eq!(render.clip, Clip::corners(0, 0, 99, 99));
        assert_eq!(
            render.buffers.get(BufferId::Background),
            background_before.as_slice()
        );
        assert_eq!(render.buffers.get(BufferId::Shown), shown_before.as_slice());
        assert_eq!(render.queue.pending(), 0);
        assert!(framebuffer.dirty.is_empty());
        assert!(framebuffer.pixels.iter().all(|&pixel| pixel == 0));
    }

    fn fill_all_buckets(render: &mut Render) {
        for delay in 1..=crate::render::BUCKET_SLOTS as u16 {
            render
                .queue
                .queue(
                    DrawOp {
                        rect: Rect::new(0, 0, 8, 8),
                        source: BufferId::Background,
                        dest: BufferId::Shown,
                        mode: MODE_PRESENT,
                    },
                    delay,
                )
                .unwrap();
        }
        assert_eq!(render.queue.pending(), crate::render::BUCKET_SLOTS);
    }

    #[test]
    fn enqueue_failure_restores_the_clip_and_leaves_buffers_untouched() {
        let scr = scene("NIGHT.SCR");
        let mut render = Render::new(640, 480);
        let mut framebuffer = Framebuffer::new(640, 480, ZERO);
        render.clip = Clip::corners(0, 0, 99, 99);
        fill_all_buckets(&mut render);
        let background_before = render.buffers.get(BufferId::Background).to_vec();
        let shown_before = render.buffers.get(BufferId::Shown).to_vec();
        assert_eq!(
            compose_backdrop(&mut render, &mut framebuffer, &scr),
            Err(Error::BudgetExceeded)
        );
        assert_eq!(render.clip, Clip::corners(0, 0, 99, 99));
        assert_eq!(
            render.buffers.get(BufferId::Background),
            background_before.as_slice()
        );
        assert_eq!(render.buffers.get(BufferId::Shown), shown_before.as_slice());
        assert_eq!(render.queue.pending(), crate::render::BUCKET_SLOTS);
        assert!(framebuffer.dirty.is_empty());
        assert!(framebuffer.pixels.iter().all(|&pixel| pixel == 0));
    }

    #[test]
    fn sprite_enqueue_failure_leaves_shown_untouched() {
        let set = bitmap("MJJOG2.BMP");
        let frame = &set.frames[0];
        let mut render = Render::new(640, 480);
        let mut framebuffer = Framebuffer::new(640, 480, ZERO);
        fill_all_buckets(&mut render);
        let shown_before = render.buffers.get(BufferId::Shown).to_vec();
        assert_eq!(
            compose_sprite(
                &mut render,
                &mut framebuffer,
                frame,
                50,
                60,
                BlitFlags::default()
            ),
            Err(Error::BudgetExceeded)
        );
        assert_eq!(render.buffers.get(BufferId::Shown), shown_before.as_slice());
        assert_eq!(render.queue.pending(), crate::render::BUCKET_SLOTS);
        assert!(framebuffer.dirty.is_empty());
        assert!(framebuffer.pixels.iter().all(|&pixel| pixel == 0));
    }
}
