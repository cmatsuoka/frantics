use crate::dirty::Rect;

pub const PIXEL_MASK: u8 = 0x0F;

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct Clip {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
    pub enabled: bool,
}

impl Clip {
    pub const fn full(width: i32, height: i32) -> Self {
        Self {
            left: 0,
            top: 0,
            right: width - 1,
            bottom: height - 1,
            enabled: false,
        }
    }

    pub const fn corners(left: i32, top: i32, right: i32, bottom: i32) -> Self {
        Self {
            left,
            top,
            right,
            bottom,
            enabled: true,
        }
    }

    pub fn set_corners(&mut self, left: i32, top: i32, right: i32, bottom: i32) {
        self.left = left;
        self.top = top;
        self.right = right;
        self.bottom = bottom;
        self.enabled = true;
    }

    pub fn reset(&mut self, width: i32, height: i32) {
        self.left = 0;
        self.top = 0;
        self.right = width - 1;
        self.bottom = height - 1;
        self.enabled = false;
    }

    pub fn bounds(&self, width: i32, height: i32) -> Rect {
        if self.enabled {
            Rect::new(
                self.left,
                self.top,
                self.right - self.left + 1,
                self.bottom - self.top + 1,
            )
        } else {
            Rect::new(0, 0, width, height)
        }
    }

    pub fn clamp(&self, rect: Rect, width: i32, height: i32) -> Option<Rect> {
        rect.intersect(&self.bounds(width, height))
    }
}

#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub struct BlitFlags {
    pub mirror_x: bool,
    pub mirror_y: bool,
}

#[derive(Copy, Clone, Debug)]
pub struct SourceImage<'a> {
    pub width: i32,
    pub height: i32,
    pub pixels: &'a [u8],
}

pub fn fill_rect(
    dst: &mut [u8],
    width: i32,
    height: i32,
    clip: &Clip,
    rect: Rect,
    color: u8,
) -> Option<Rect> {
    let clipped = clip.clamp(rect, width, height)?;
    let color = color & PIXEL_MASK;
    for y in clipped.y..clipped.bottom() {
        let row = y as usize * width as usize;
        for x in clipped.x..clipped.right() {
            dst[row + x as usize] = color;
        }
    }
    Some(clipped)
}

pub fn clear(dst: &mut [u8], color: u8) {
    for pixel in dst {
        *pixel = color & PIXEL_MASK;
    }
}

pub fn copy_rect(
    dst: &mut [u8],
    width: i32,
    height: i32,
    clip: &Clip,
    dst_rect: Rect,
    src: &[u8],
    src_width: i32,
    src_height: i32,
    src_x: i32,
    src_y: i32,
) -> Option<Rect> {
    let clipped = clip.clamp(dst_rect, width, height)?;
    let offset_x = src_x + (clipped.x - dst_rect.x);
    let offset_y = src_y + (clipped.y - dst_rect.y);
    for y in 0..clipped.h {
        let sy = offset_y + y;
        if sy < 0 || sy >= src_height {
            continue;
        }
        let dst_row = (clipped.y + y) as usize * width as usize;
        let src_row = sy as usize * src_width as usize;
        for x in 0..clipped.w {
            let sx = offset_x + x;
            if sx < 0 || sx >= src_width {
                continue;
            }
            dst[dst_row + (clipped.x + x) as usize] = src[src_row + sx as usize] & PIXEL_MASK;
        }
    }
    Some(clipped)
}

pub fn blit_sprite(
    dst: &mut [u8],
    width: i32,
    height: i32,
    clip: &Clip,
    sprite: SourceImage<'_>,
    x: i32,
    y: i32,
    flags: BlitFlags,
) -> Option<Rect> {
    let dest = Rect::new(x, y, sprite.width, sprite.height);
    let clipped = clip.clamp(dest, width, height)?;
    for dy in 0..clipped.h {
        let local_y = clipped.y - y + dy;
        let sy = if flags.mirror_y {
            sprite.height - 1 - local_y
        } else {
            local_y
        };
        if sy < 0 || sy >= sprite.height {
            continue;
        }
        let dst_row = (clipped.y + dy) as usize * width as usize;
        let src_row = sy as usize * sprite.width as usize;
        for dx in 0..clipped.w {
            let local_x = clipped.x - x + dx;
            let sx = if flags.mirror_x {
                sprite.width - 1 - local_x
            } else {
                local_x
            };
            if sx < 0 || sx >= sprite.width {
                continue;
            }
            let source = sprite.pixels[src_row + sx as usize] & PIXEL_MASK;
            if source == 0 {
                continue;
            }
            let mask = if source != 0 { PIXEL_MASK } else { 0 };
            let target = &mut dst[dst_row + (clipped.x + dx) as usize];
            *target = (*target & !mask) | (source & mask);
        }
    }
    Some(clipped)
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec;

    #[test]
    fn clip_uses_inclusive_corners() {
        let clip = Clip::corners(5, 4, 9, 8);
        let bounds = Rect::new(0, 0, 100, 100);
        assert_eq!(clip.clamp(bounds, 640, 480), Some(Rect::new(5, 4, 5, 5)));
        assert_eq!(clip.clamp(Rect::new(9, 8, 1, 1), 640, 480), Some(Rect::new(9, 8, 1, 1)));
        assert_eq!(clip.clamp(Rect::new(10, 8, 1, 1), 640, 480), None);
        let full = Clip::full(640, 480);
        assert_eq!(full.clamp(Rect::new(630, 470, 20, 20), 640, 480), Some(Rect::new(630, 470, 10, 10)));
    }

    #[test]
    fn fill_and_copy_clip_to_the_canvas() {
        let clip = Clip::full(10, 10);
        let mut pixels = vec![0u8; 100];
        assert_eq!(
            fill_rect(&mut pixels, 10, 10, &clip, Rect::new(-2, 1, 3, 2), 7),
            Some(Rect::new(0, 1, 1, 2))
        );
        assert_eq!(pixels[1 * 10], 7);
        assert_eq!(pixels[2 * 10], 7);
        let mut target = vec![0u8; 100];
        copy_rect(&mut target, 10, 10, &clip, Rect::new(2, 2, 10, 10), &pixels, 10, 10, 0, 0);
        assert_eq!(target[2 * 10 + 2], 0);
        assert_eq!(target[3 * 10 + 2], 7);
    }

    #[test]
    fn sprite_blit_keeps_index_zero_transparent() {
        let clip = Clip::full(4, 4);
        let sprite = SourceImage {
            width: 2,
            height: 2,
            pixels: &[0, 1, 2, 0],
        };
        let mut dst = vec![5u8; 16];
        blit_sprite(&mut dst, 4, 4, &clip, sprite, 1, 1, BlitFlags::default());
        assert_eq!(&dst[5..7], &[5, 1]);
        assert_eq!(&dst[9..11], &[2, 5]);
    }

    #[test]
    fn sprite_mirror_flips_source_sampling() {
        let clip = Clip::full(4, 4);
        let sprite = SourceImage {
            width: 2,
            height: 2,
            pixels: &[0, 1, 2, 0],
        };
        let mut dst = vec![5u8; 16];
        blit_sprite(
            &mut dst,
            4,
            4,
            &clip,
            sprite,
            0,
            0,
            BlitFlags {
                mirror_x: true,
                mirror_y: false,
            },
        );
        assert_eq!(&dst[0..2], &[1, 5]);
        assert_eq!(&dst[4..6], &[5, 2]);
    }

    #[test]
    fn clipped_sprite_samples_the_correct_source_pixels() {
        let clip = Clip::full(5, 5);
        let sprite = SourceImage {
            width: 4,
            height: 4,
            pixels: &[1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 1],
        };
        let mut dst = vec![0u8; 25];
        let rect = blit_sprite(&mut dst, 5, 5, &clip, sprite, -1, 0, BlitFlags::default());
        assert_eq!(rect, Some(Rect::new(0, 0, 3, 4)));
        assert_eq!(dst[0], 2);
        assert_eq!(dst[1], 3);
        assert_eq!(dst[2], 4);
        assert_eq!(dst[3 * 5], 14);
    }
}
