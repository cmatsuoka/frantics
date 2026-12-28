//! Indexed drawing primitives and the deferred draw queue.
//!
//! Primitives work on palette-index planes (one low nibble per pixel);
//! scene updates are enqueued as rect copies between planes and flushed in
//! a fixed order, presenting the shown plane into the output framebuffer.

use crate::dirty::Rect;

/// Low nibble of each byte holds the palette index; high bits are masked.
pub const PIXEL_MASK: u8 = 0x0F;

/// Inclusive-corner clip window; a disabled window covers the whole canvas.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct Clip {
    left: i32,
    top: i32,
    right: i32,
    bottom: i32,
    enabled: bool,
}

impl Clip {
    pub const fn full(width: i32, height: i32) -> Self {
        Self {
            left: 0,
            top: 0,
            right: width.saturating_sub(1),
            bottom: height.saturating_sub(1),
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
        self.right = width.saturating_sub(1);
        self.bottom = height.saturating_sub(1);
        self.enabled = false;
    }

    pub fn bounds(&self, width: i32, height: i32) -> Rect {
        if self.enabled {
            Rect::new(
                self.left,
                self.top,
                self.right.saturating_add(1).saturating_sub(self.left),
                self.bottom.saturating_add(1).saturating_sub(self.top),
            )
        } else {
            Rect::new(0, 0, width, height)
        }
    }

    /// Intersect with the window and the canvas; None if nothing remains.
    pub fn clamp(&self, rect: Rect, width: i32, height: i32) -> Option<Rect> {
        let clipped = rect.intersect(&self.bounds(width, height))?;
        clipped.intersect(&Rect::new(0, 0, width, height))
    }
}

/// Optional mirroring of source sampling.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub struct BlitFlags {
    pub mirror_x: bool,
    pub mirror_y: bool,
}

/// Indexed source plane plus its dimensions.
#[derive(Copy, Clone, Debug)]
pub struct SourceImage<'a> {
    pub width: i32,
    pub height: i32,
    pub pixels: &'a [u8],
}

fn surface_len(width: i32, height: i32) -> Option<usize> {
    let width = usize::try_from(width).ok()?;
    let height = usize::try_from(height).ok()?;
    width.checked_mul(height)
}

// Plane lengths may be truncated below width*height; only whole rows that
// actually fit are drawable.
fn valid_surface(width: i32, height: i32, len: usize) -> Option<Rect> {
    if width <= 0 {
        return None;
    }
    let rows = len / width as usize;
    let valid_height = rows.min(height.max(0) as usize);
    if valid_height == 0 {
        return None;
    }
    Some(Rect::new(0, 0, width, valid_height as i32))
}

fn touched_rect(touched: Option<(i32, i32, i32, i32)>) -> Option<Rect> {
    let (x0, y0, x1, y1) = touched?;
    Some(Rect::new(x0, y0, x1 - x0 + 1, y1 - y0 + 1))
}

fn extend_touched(touched: &mut Option<(i32, i32, i32, i32)>, x: i32, y: i32) {
    *touched = Some(match *touched {
        Some((x0, y0, x1, y1)) => (x0.min(x), y0.min(y), x1.max(x), y1.max(y)),
        None => (x, y, x, y),
    });
}

/// Fill `rect` with a palette index, clipped to the window; returns the
/// clipped rect, or None if nothing was drawn or the surface doesn't match.
pub fn fill_rect(
    dst: &mut [u8],
    width: i32,
    height: i32,
    clip: &Clip,
    rect: Rect,
    color: u8,
) -> Option<Rect> {
    if dst.len() != surface_len(width, height)? {
        return None;
    }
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

/// Copies a region of `src` so that `src[src_x, src_y]` lands on the origin
/// of `dst_rect`; source pixels outside `src` are skipped. Returns the rect
/// actually written.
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
    if dst.len() != surface_len(width, height)? {
        return None;
    }
    if src.len() != surface_len(src_width, src_height)? {
        return None;
    }
    let clipped = clip.clamp(dst_rect, width, height)?;
    let offset_x = src_x as i64 + (clipped.x as i64 - dst_rect.x as i64);
    let offset_y = src_y as i64 + (clipped.y as i64 - dst_rect.y as i64);
    let mut touched: Option<(i32, i32, i32, i32)> = None;
    for y in 0..clipped.h {
        let sy = offset_y + y as i64;
        if sy < 0 || sy >= src_height as i64 {
            continue;
        }
        let dst_row = (clipped.y + y) as usize * width as usize;
        let src_row = sy as usize * src_width as usize;
        for x in 0..clipped.w {
            let sx = offset_x + x as i64;
            if sx < 0 || sx >= src_width as i64 {
                continue;
            }
            let px = clipped.x + x;
            let py = clipped.y + y;
            dst[dst_row + px as usize] = src[src_row + sx as usize] & PIXEL_MASK;
            extend_touched(&mut touched, px, py);
        }
    }
    touched_rect(touched)
}

/// Blits an indexed sprite at (x, y) with optional mirroring. Palette index
/// 0 is transparent. Returns the bbox of opaque pixels written, or None if
/// nothing was drawn.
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
    if dst.len() != surface_len(width, height)? {
        return None;
    }
    if sprite.pixels.len() != surface_len(sprite.width, sprite.height)? {
        return None;
    }
    let dest = Rect::new(x, y, sprite.width, sprite.height);
    let clipped = clip.clamp(dest, width, height)?;
    let mut touched: Option<(i32, i32, i32, i32)> = None;
    for dy in 0..clipped.h {
        let local_y = clipped.y as i64 - y as i64 + dy as i64;
        let sy = if flags.mirror_y {
            sprite.height as i64 - 1 - local_y
        } else {
            local_y
        };
        if sy < 0 || sy >= sprite.height as i64 {
            continue;
        }
        let dst_row = (clipped.y + dy) as usize * width as usize;
        let src_row = sy as usize * sprite.width as usize;
        for dx in 0..clipped.w {
            let local_x = clipped.x as i64 - x as i64 + dx as i64;
            let sx = if flags.mirror_x {
                sprite.width as i64 - 1 - local_x
            } else {
                local_x
            };
            if sx < 0 || sx >= sprite.width as i64 {
                continue;
            }
            let source = sprite.pixels[src_row + sx as usize] & PIXEL_MASK;
            if source == 0 {
                continue;
            }
            let px = clipped.x + dx;
            let py = clipped.y + dy;
            let target = &mut dst[dst_row + px as usize];
            *target = (*target & !PIXEL_MASK) | source;
            extend_touched(&mut touched, px, py);
        }
    }
    touched_rect(touched)
}

/// Number of delay buckets in the draw queue.
pub const BUCKET_SLOTS: usize = 20;
/// The only supported draw mode (rect present).
pub const MODE_PRESENT: u8 = 1;

/// The three scene planes. Ops destined for `Compose` trigger a present of
/// the `Shown` plane into the framebuffer; other ops copy plane-to-plane.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum BufferId {
    Shown = 0,
    Compose = 1,
    Background = 2,
}

impl BufferId {
    const fn index(self) -> usize {
        self as usize
    }
}

/// Order in which (source, dest) bucket pairs are drained each flush.
// The spec's table also holds a dormant mode-4 dummy key holding -1; it is
// unrepresentable as a BufferId and unobservable because queueing rejects
// any mode other than 1, so it is omitted here.
pub const DEFAULT_FLUSH_ORDER: [(BufferId, BufferId); 6] = [
    (BufferId::Shown, BufferId::Compose),
    (BufferId::Background, BufferId::Shown),
    (BufferId::Compose, BufferId::Background),
    (BufferId::Compose, BufferId::Shown),
    (BufferId::Shown, BufferId::Background),
    (BufferId::Background, BufferId::Compose),
];

/// Three equally sized indexed planes composing one scene.
#[derive(Clone, Debug)]
pub struct SceneBuffers {
    pub width: i32,
    pub height: i32,
    planes: [alloc::vec::Vec<u8>; 3],
}

impl SceneBuffers {
    pub fn new(width: i32, height: i32) -> Self {
        let len = width.max(0) as usize * height.max(0) as usize;
        Self {
            width,
            height,
            planes: [
                alloc::vec![0; len],
                alloc::vec![0; len],
                alloc::vec![0; len],
            ],
        }
    }

    pub fn get(&self, id: BufferId) -> &[u8] {
        &self.planes[id.index()]
    }

    pub fn get_mut(&mut self, id: BufferId) -> &mut [u8] {
        &mut self.planes[id.index()]
    }

    pub fn clear_all(&mut self, color: u8) {
        for plane in &mut self.planes {
            clear(plane, color);
        }
    }

    /// Rect copy between planes; a no-op when both are the same plane.
    pub fn copy(&mut self, source: BufferId, dest: BufferId, rect: Rect) {
        if source == dest {
            return;
        }
        let width = self.width;
        let height = self.height;
        let source = source.index();
        let dest = dest.index();
        if source < dest {
            let (low, high) = self.planes.split_at_mut(dest);
            copy_buffer(&low[source], &mut high[0], width, height, rect);
        } else {
            let (low, high) = self.planes.split_at_mut(source);
            copy_buffer(&high[0], &mut low[dest], width, height, rect);
        }
    }
}

/// One queued rect copy from a source plane to a dest plane.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct DrawOp {
    pub rect: Rect,
    pub source: BufferId,
    pub dest: BufferId,
    pub mode: u8,
}

/// Ops sharing the same (source, dest, delay) triple.
#[derive(Clone, Debug)]
struct Bucket {
    source: BufferId,
    dest: BufferId,
    delay: u16,
    ops: alloc::vec::Vec<DrawOp>,
}

/// Deferred rect-copy queue. Ops are grouped into buckets by
/// (source, dest, delay); only delay-0 buckets drain on flush, and every
/// flush ages all delays down by one.
#[derive(Clone, Debug)]
pub struct DrawQueue {
    buckets: [Option<Bucket>; BUCKET_SLOTS],
}

impl Default for DrawQueue {
    fn default() -> Self {
        Self {
            buckets: core::array::from_fn(|_| None),
        }
    }
}

impl DrawQueue {
    pub fn new() -> Self {
        Self::default()
    }

    /// Queues one op: empty rects are dropped, other modes rejected. The
    /// op lands after the last overlapping op in its bucket so later
    /// enqueues paint over earlier ones; a full queue is BudgetExceeded.
    pub fn queue(&mut self, op: DrawOp, delay: u16) -> Result<(), crate::error::Error> {
        if op.mode != MODE_PRESENT {
            return Err(crate::error::Error::Unsupported);
        }
        if op.rect.is_empty() {
            return Ok(());
        }
        let index = match self
            .buckets
            .iter()
            .position(|bucket| matches!(bucket, Some(b) if b.source == op.source && b.dest == op.dest && b.delay == delay))
        {
            Some(index) => index,
            None => {
                let index = self
                    .buckets
                    .iter()
                    .position(Option::is_none)
                    .ok_or(crate::error::Error::BudgetExceeded)?;
                self.buckets[index] = Some(Bucket {
                    source: op.source,
                    dest: op.dest,
                    delay,
                    ops: alloc::vec::Vec::new(),
                });
                index
            }
        };
        let bucket = self.buckets[index].as_mut().expect("bucket exists");
        let insert = bucket
            .ops
            .iter()
            .rposition(|queued| intersects(&queued.rect, &op.rect))
            .map(|position| position + 1)
            .unwrap_or(bucket.ops.len());
        bucket.ops.insert(insert, op);
        Ok(())
    }

    /// True if the pair+delay fits an existing bucket or a free slot.
    pub fn accepts(&self, source: BufferId, dest: BufferId, delay: u16) -> bool {
        let matched = self.buckets.iter().any(|bucket| {
            matches!(bucket, Some(entry) if entry.source == source && entry.dest == dest && entry.delay == delay)
        });
        matched || self.buckets.iter().any(Option::is_none)
    }

    fn take_ready(&mut self, source: BufferId, dest: BufferId) -> alloc::vec::Vec<DrawOp> {
        let mut taken = alloc::vec::Vec::new();
        for bucket in &mut self.buckets {
            let Some(entry) = bucket else { continue };
            if entry.source == source && entry.dest == dest && entry.delay == 0 {
                taken.append(&mut entry.ops);
            }
        }
        self.buckets
            .iter_mut()
            .filter(|bucket| matches!(bucket, Some(entry) if entry.ops.is_empty()))
            .for_each(|bucket| *bucket = None);
        taken
    }

    /// Ages every bucket delay by one (wrapping).
    pub fn age(&mut self) {
        for bucket in self.buckets.iter_mut().flatten() {
            bucket.delay = bucket.delay.wrapping_sub(1);
        }
    }

    /// True if a ready bucket for the pair holds an op whose 8-pixel column
    /// band overlaps `rect`.
    pub fn overlap(&self, rect: Rect, source: BufferId, dest: BufferId) -> bool {
        self.buckets.iter().flatten().any(|bucket| {
            if bucket.source != source || bucket.dest != dest || bucket.delay != 0 {
                return false;
            }
            bucket.ops.iter().any(|op| columns_overlap(&op.rect, &rect))
        })
    }

    pub fn pending(&self) -> usize {
        self.buckets
            .iter()
            .flatten()
            .map(|bucket| bucket.ops.len())
            .sum()
    }
}

fn intersects(a: &Rect, b: &Rect) -> bool {
    a.intersect(b).is_some()
}

// Overlap is tested on row bands and 8-pixel column bands, the granularity
// the queue quantizes ops to.
fn columns_overlap(a: &Rect, b: &Rect) -> bool {
    if a.is_empty() || b.is_empty() || a.bottom() <= b.y || b.bottom() <= a.y {
        return false;
    }
    let a_left = a.x >> 3;
    let a_right = (a.right() - 1) >> 3;
    let b_left = b.x >> 3;
    let b_right = (b.right() - 1) >> 3;
    a_left <= b_right && b_left <= a_right
}

/// Scene renderer: the three planes, the active clip window, and the
/// deferred draw queue.
pub struct Render {
    pub buffers: SceneBuffers,
    pub clip: Clip,
    pub queue: DrawQueue,
}

impl Render {
    pub fn new(width: i32, height: i32) -> Self {
        Self {
            buffers: SceneBuffers::new(width, height),
            clip: Clip::full(width, height),
            queue: DrawQueue::new(),
        }
    }

    /// Clips an op to the active window, expands it to 8-pixel column
    /// boundaries, and queues it. Ops that clip away entirely are dropped.
    pub fn enqueue(&mut self, op: DrawOp, delay: u16) -> Result<(), crate::error::Error> {
        let Some(rect) = self
            .clip
            .clamp(op.rect, self.buffers.width, self.buffers.height)
        else {
            return Ok(());
        };
        let x8 = rect.x >> 3;
        let w8 = (rect.x & 7).saturating_add(rect.w).saturating_add(7) >> 3;
        if w8 == 0 {
            return Ok(());
        }
        let rect = Rect::new(x8 << 3, rect.y, w8 << 3, rect.h);
        self.queue.queue(DrawOp { rect, ..op }, delay)
    }

    /// Drains ready buckets in the given pair order: ops destined for
    /// Compose present the Shown plane into the framebuffer, the rest copy
    /// plane-to-plane. Ages delays afterwards.
    pub fn flush(
        &mut self,
        order: &[(BufferId, BufferId)],
        framebuffer: &mut crate::framebuffer::Framebuffer,
    ) {
        for &(source, dest) in order {
            let ops = self.queue.take_ready(source, dest);
            for op in ops {
                if dest == BufferId::Compose {
                    self.present(BufferId::Shown, op.rect, framebuffer);
                } else {
                    self.buffers.copy(source, dest, op.rect);
                }
            }
        }
        self.queue.age();
    }

    /// Copies a plane rect into the framebuffer, clamped to the intersection
    /// of the plane and framebuffer extents, and marks it dirty.
    fn present(
        &self,
        source: BufferId,
        rect: Rect,
        framebuffer: &mut crate::framebuffer::Framebuffer,
    ) {
        let width = self.buffers.width;
        let plane = self.buffers.get(source);
        let Some(plane_bounds) = valid_surface(width, self.buffers.height, plane.len()) else {
            return;
        };
        let fb_width = framebuffer.width as i32;
        let Some(fb_bounds) = valid_surface(
            fb_width,
            framebuffer.height as i32,
            framebuffer.pixels.len(),
        ) else {
            return;
        };
        let Some(target) = rect
            .intersect(&plane_bounds)
            .and_then(|rect| rect.intersect(&fb_bounds))
        else {
            return;
        };
        let width = width as usize;
        let fb_width = fb_width as usize;
        for y in target.y..target.bottom() {
            let y = y as usize;
            let src_start = y * width + target.x as usize;
            let dst_start = y * fb_width + target.x as usize;
            let len = target.w as usize;
            let (Some(src_row), Some(dst_row)) = (
                plane.get(src_start..src_start + len),
                framebuffer.pixels.get_mut(dst_start..dst_start + len),
            ) else {
                continue;
            };
            for (dst, src) in dst_row.iter_mut().zip(src_row) {
                *dst = src & PIXEL_MASK;
            }
        }
        framebuffer.mark_dirty(target);
    }
}

fn copy_buffer(src: &[u8], dst: &mut [u8], width: i32, height: i32, rect: Rect) {
    if width <= 0 {
        return;
    }
    let width = width as usize;
    let rows = (src.len() / width).min(dst.len() / width);
    let valid_height = rows.min(height.max(0) as usize);
    if valid_height == 0 {
        return;
    }
    let Some(rect) = rect.intersect(&Rect::new(0, 0, width as i32, valid_height as i32)) else {
        return;
    };
    for y in rect.y..rect.bottom() {
        let row = y as usize * width;
        let start = row + rect.x as usize;
        let len = rect.w as usize;
        let (Some(src_row), Some(dst_row)) =
            (src.get(start..start + len), dst.get_mut(start..start + len))
        else {
            continue;
        };
        for (dst, src) in dst_row.iter_mut().zip(src_row) {
            *dst = src & PIXEL_MASK;
        }
    }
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
        assert_eq!(
            clip.clamp(Rect::new(9, 8, 1, 1), 640, 480),
            Some(Rect::new(9, 8, 1, 1))
        );
        assert_eq!(clip.clamp(Rect::new(10, 8, 1, 1), 640, 480), None);
        let full = Clip::full(640, 480);
        assert_eq!(
            full.clamp(Rect::new(630, 470, 20, 20), 640, 480),
            Some(Rect::new(630, 470, 10, 10))
        );
    }

    #[test]
    fn fill_and_copy_clip_to_the_canvas() {
        let clip = Clip::full(10, 10);
        let mut pixels = vec![0u8; 100];
        assert_eq!(
            fill_rect(&mut pixels, 10, 10, &clip, Rect::new(-2, 1, 3, 2), 7),
            Some(Rect::new(0, 1, 1, 2))
        );
        assert_eq!(pixels[10], 7);
        assert_eq!(pixels[20], 7);
        let mut target = vec![0u8; 100];
        copy_rect(
            &mut target,
            10,
            10,
            &clip,
            Rect::new(2, 2, 10, 10),
            &pixels,
            10,
            10,
            0,
            0,
        );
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

    #[test]
    fn clip_window_larger_than_canvas_is_clamped() {
        let clip = Clip::corners(0, 0, 100, 100);
        let mut pixels = vec![0u8; 100];
        assert_eq!(
            fill_rect(&mut pixels, 10, 10, &clip, Rect::new(5, 5, 50, 50), 7),
            Some(Rect::new(5, 5, 5, 5))
        );
        assert_eq!(pixels[5 * 10 + 5], 7);
        assert_eq!(pixels[9 * 10 + 9], 7);
        assert_eq!(pixels[4 * 10 + 4], 0);
        let negative = Clip::corners(-5, -5, 5, 5);
        assert_eq!(
            fill_rect(&mut pixels, 10, 10, &negative, Rect::new(0, 0, 10, 10), 3),
            Some(Rect::new(0, 0, 6, 6))
        );
    }

    #[test]
    fn enabled_clip_window_restricts_primitives() {
        let clip = Clip::corners(1, 1, 2, 2);
        let mut pixels = vec![0u8; 100];
        assert_eq!(
            fill_rect(&mut pixels, 10, 10, &clip, Rect::new(0, 0, 10, 10), 9),
            Some(Rect::new(1, 1, 2, 2))
        );
        assert_eq!(pixels[11], 9);
        assert_eq!(pixels[12], 9);
        assert_eq!(pixels[21], 9);
        assert_eq!(pixels[22], 9);
        assert_eq!(pixels[0], 0);
        assert_eq!(pixels[3 * 10 + 3], 0);
        let sprite = SourceImage {
            width: 4,
            height: 4,
            pixels: &[1; 16],
        };
        assert_eq!(
            blit_sprite(
                &mut pixels,
                10,
                10,
                &clip,
                sprite,
                0,
                0,
                BlitFlags::default()
            ),
            Some(Rect::new(1, 1, 2, 2))
        );
    }

    #[test]
    fn mismatched_surface_lengths_are_rejected() {
        let clip = Clip::full(10, 10);
        let mut short = vec![0u8; 50];
        assert_eq!(
            fill_rect(&mut short, 10, 10, &clip, Rect::new(0, 0, 5, 5), 3),
            None
        );
        let sprite = SourceImage {
            width: 2,
            height: 2,
            pixels: &[1, 2, 3, 4],
        };
        assert_eq!(
            blit_sprite(
                &mut short,
                10,
                10,
                &clip,
                sprite,
                0,
                0,
                BlitFlags::default()
            ),
            None
        );
        assert_eq!(
            copy_rect(
                &mut short,
                10,
                10,
                &clip,
                Rect::new(0, 0, 4, 4),
                &[1; 16],
                4,
                4,
                0,
                0
            ),
            None
        );
        let mut dst = vec![0u8; 100];
        let bad_sprite = SourceImage {
            width: 2,
            height: 2,
            pixels: &[1, 2, 3],
        };
        assert_eq!(
            blit_sprite(
                &mut dst,
                10,
                10,
                &clip,
                bad_sprite,
                0,
                0,
                BlitFlags::default()
            ),
            None
        );
        assert_eq!(
            copy_rect(
                &mut dst,
                10,
                10,
                &clip,
                Rect::new(0, 0, 4, 4),
                &[0],
                2,
                2,
                0,
                0
            ),
            None
        );
    }

    #[test]
    fn negative_and_overflowing_dimensions_are_rejected() {
        let clip = Clip::full(4, 4);
        let mut dst = vec![0u8; 16];
        let sprite = SourceImage {
            width: 1,
            height: 1,
            pixels: &[1],
        };
        for (width, height) in [(-4, 4), (4, -4), (i32::MIN, 1), (i32::MAX, i32::MAX)] {
            assert_eq!(
                fill_rect(&mut dst, width, height, &clip, Rect::new(0, 0, 1, 1), 1),
                None
            );
            assert_eq!(
                blit_sprite(
                    &mut dst,
                    width,
                    height,
                    &clip,
                    sprite,
                    0,
                    0,
                    BlitFlags::default()
                ),
                None
            );
            assert_eq!(
                copy_rect(
                    &mut dst,
                    width,
                    height,
                    &clip,
                    Rect::new(0, 0, 1, 1),
                    &[2],
                    1,
                    1,
                    0,
                    0
                ),
                None
            );
        }
        assert_eq!(
            copy_rect(
                &mut dst,
                4,
                4,
                &clip,
                Rect::new(0, 0, 1, 1),
                &[2],
                -1,
                1,
                0,
                0
            ),
            None
        );
        assert_eq!(
            copy_rect(
                &mut dst,
                4,
                4,
                &clip,
                Rect::new(0, 0, 1, 1),
                &[2],
                1,
                -1,
                0,
                0
            ),
            None
        );
        let bad_width = SourceImage {
            width: -1,
            height: 1,
            pixels: &[1],
        };
        let bad_height = SourceImage {
            width: 1,
            height: -1,
            pixels: &[1],
        };
        let overflowing = SourceImage {
            width: i32::MAX,
            height: i32::MAX,
            pixels: &[1],
        };
        for bad in [bad_width, bad_height, overflowing] {
            assert_eq!(
                blit_sprite(&mut dst, 4, 4, &clip, bad, 0, 0, BlitFlags::default()),
                None
            );
        }
    }

    #[test]
    fn clip_full_and_reset_saturate_extreme_dimensions() {
        let mut clip = Clip::full(i32::MIN, i32::MIN);
        assert_eq!(clip.left, 0);
        assert_eq!(clip.top, 0);
        assert_eq!(clip.right, i32::MIN);
        assert_eq!(clip.bottom, i32::MIN);
        assert!(!clip.enabled);
        let full = Clip::full(i32::MAX, 0);
        assert_eq!(full.right, i32::MAX - 1);
        assert_eq!(full.bottom, -1);
        clip.set_corners(1, 2, 3, 4);
        clip.reset(i32::MIN, i32::MIN);
        assert_eq!(clip.left, 0);
        assert_eq!(clip.top, 0);
        assert_eq!(clip.right, i32::MIN);
        assert_eq!(clip.bottom, i32::MIN);
        assert!(!clip.enabled);
    }

    #[test]
    fn copy_rect_handles_extreme_source_offsets_with_partial_clipping() {
        let clip = Clip::full(4, 4);
        let src = [1u8; 16];
        let mut dst = vec![0u8; 16];
        let partial = Rect::new(-2, -2, 4, 4);
        assert_eq!(
            copy_rect(
                &mut dst,
                4,
                4,
                &clip,
                partial,
                &src,
                4,
                4,
                i32::MAX,
                i32::MAX
            ),
            None
        );
        assert_eq!(
            copy_rect(
                &mut dst,
                4,
                4,
                &clip,
                partial,
                &src,
                4,
                4,
                i32::MAX - 2,
                i32::MAX - 2
            ),
            None
        );
        assert_eq!(
            copy_rect(
                &mut dst,
                4,
                4,
                &clip,
                partial,
                &src,
                4,
                4,
                i32::MIN,
                i32::MIN
            ),
            None
        );
        assert_eq!(
            copy_rect(
                &mut dst,
                4,
                4,
                &clip,
                Rect::new(0, 0, 10, 10),
                &src,
                4,
                4,
                i32::MAX,
                0
            ),
            None
        );
        assert!(dst.iter().all(|&pixel| pixel == 0));
    }

    #[test]
    fn sprite_mirror_y_flips_source_rows() {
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
                mirror_x: false,
                mirror_y: true,
            },
        );
        assert_eq!(&dst[0..2], &[2, 5]);
        assert_eq!(&dst[4..6], &[5, 1]);
    }

    #[test]
    fn copy_rect_skips_source_pixels_out_of_bounds() {
        let clip = Clip::full(4, 4);
        let src = [1u8, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 1];
        let mut dst = vec![0u8; 16];
        assert_eq!(
            copy_rect(
                &mut dst,
                4,
                4,
                &clip,
                Rect::new(-2, -2, 4, 4),
                &src,
                4,
                4,
                0,
                0
            ),
            Some(Rect::new(0, 0, 2, 2))
        );
        assert_eq!(dst[0], 11);
        assert_eq!(dst[1], 12);
        assert_eq!(dst[4], 15);
        assert_eq!(dst[5], 1);
        let mut shifted = vec![0u8; 16];
        assert_eq!(
            copy_rect(
                &mut shifted,
                4,
                4,
                &clip,
                Rect::new(0, 0, 4, 4),
                &src,
                4,
                4,
                -3,
                -3
            ),
            Some(Rect::new(3, 3, 1, 1))
        );
        assert_eq!(shifted[3 * 4 + 3], 1);
        assert_eq!(shifted[0], 0);
    }

    #[test]
    fn fully_transparent_sprite_touches_nothing() {
        let clip = Clip::full(4, 4);
        let sprite = SourceImage {
            width: 2,
            height: 2,
            pixels: &[0, 0, 0, 0],
        };
        let mut dst = vec![5u8; 16];
        assert_eq!(
            blit_sprite(&mut dst, 4, 4, &clip, sprite, 0, 0, BlitFlags::default()),
            None
        );
        assert!(dst.iter().all(|&pixel| pixel == 5));
    }

    #[test]
    fn high_nibble_is_masked_in_fill_and_blit() {
        let clip = Clip::full(2, 2);
        let mut dst = vec![0u8; 4];
        fill_rect(&mut dst, 2, 2, &clip, Rect::new(0, 0, 2, 2), 0xF7);
        assert!(dst.iter().all(|&pixel| pixel == 0x07));
        let sprite = SourceImage {
            width: 2,
            height: 2,
            pixels: &[0xAF, 0x01, 0x02, 0x03],
        };
        blit_sprite(&mut dst, 2, 2, &clip, sprite, 0, 0, BlitFlags::default());
        assert_eq!(dst, alloc::vec![0x0F, 0x01, 0x02, 0x03]);
    }

    fn op(source: BufferId, dest: BufferId, x: i32, y: i32, w: i32, h: i32) -> DrawOp {
        DrawOp {
            rect: Rect::new(x, y, w, h),
            source,
            dest,
            mode: MODE_PRESENT,
        }
    }

    #[test]
    fn queue_rejects_unsupported_modes_and_reports_full() {
        let mut queue = DrawQueue::new();
        let mut bad = op(BufferId::Shown, BufferId::Compose, 0, 0, 1, 1);
        bad.mode = 2;
        assert_eq!(queue.queue(bad, 0), Err(crate::error::Error::Unsupported));
        for delay in 0..BUCKET_SLOTS as u16 {
            queue
                .queue(op(BufferId::Background, BufferId::Shown, 0, 0, 1, 1), delay)
                .unwrap();
        }
        assert_eq!(
            queue.queue(op(BufferId::Background, BufferId::Shown, 0, 0, 1, 1), 99),
            Err(crate::error::Error::BudgetExceeded)
        );
    }

    #[test]
    fn flush_presents_then_copies_within_one_frame() {
        let mut render = Render::new(8, 4);
        fill_rect(
            render.buffers.get_mut(BufferId::Background),
            8,
            4,
            &Clip::full(8, 4),
            Rect::new(0, 0, 8, 4),
            6,
        );
        fill_rect(
            render.buffers.get_mut(BufferId::Shown),
            8,
            4,
            &Clip::full(8, 4),
            Rect::new(0, 0, 8, 4),
            1,
        );
        render
            .enqueue(op(BufferId::Background, BufferId::Shown, 0, 0, 8, 4), 0)
            .unwrap();
        render
            .enqueue(op(BufferId::Shown, BufferId::Compose, 0, 0, 8, 4), 0)
            .unwrap();
        let mut framebuffer = crate::framebuffer::Framebuffer::new(8, 4, crate::palette::ZERO);
        render.flush(&DEFAULT_FLUSH_ORDER, &mut framebuffer);
        assert!(framebuffer.pixels.iter().all(|&pixel| pixel == 1));
        let shown = render.buffers.get(BufferId::Shown);
        assert!(shown.iter().all(|&pixel| pixel == 6));
        assert_eq!(framebuffer.dirty, vec![Rect::new(0, 0, 8, 4)]);
        assert_eq!(render.queue.pending(), 0);
    }

    #[test]
    fn overlapping_ops_keep_insertion_z_order() {
        let mut render = Render::new(8, 4);
        let mut framebuffer = crate::framebuffer::Framebuffer::new(8, 4, crate::palette::ZERO);
        fill_rect(
            render.buffers.get_mut(BufferId::Shown),
            8,
            4,
            &Clip::full(8, 4),
            Rect::new(0, 0, 8, 4),
            1,
        );
        fill_rect(
            render.buffers.get_mut(BufferId::Shown),
            8,
            4,
            &Clip::full(8, 4),
            Rect::new(2, 0, 2, 4),
            2,
        );
        render
            .enqueue(op(BufferId::Shown, BufferId::Compose, 0, 0, 4, 4), 0)
            .unwrap();
        render
            .enqueue(op(BufferId::Shown, BufferId::Compose, 2, 0, 4, 4), 0)
            .unwrap();
        render.flush(&DEFAULT_FLUSH_ORDER, &mut framebuffer);
        assert_eq!(framebuffer.pixels[0], 1);
        assert_eq!(framebuffer.pixels[2], 2);
        assert_eq!(framebuffer.pixels[4], 1);
        assert_eq!(framebuffer.pixels[5], 1);
    }

    #[test]
    fn delayed_ops_wait_one_age_pass() {
        let mut render = Render::new(4, 2);
        let mut framebuffer = crate::framebuffer::Framebuffer::new(4, 2, crate::palette::ZERO);
        fill_rect(
            render.buffers.get_mut(BufferId::Shown),
            4,
            2,
            &Clip::full(4, 2),
            Rect::new(0, 0, 4, 2),
            9,
        );
        render
            .enqueue(op(BufferId::Shown, BufferId::Compose, 0, 0, 4, 2), 1)
            .unwrap();
        render.flush(&DEFAULT_FLUSH_ORDER, &mut framebuffer);
        assert_eq!(framebuffer.dirty.len(), 0);
        assert_eq!(render.queue.pending(), 1);
        render.flush(&DEFAULT_FLUSH_ORDER, &mut framebuffer);
        assert_eq!(framebuffer.dirty, vec![Rect::new(0, 0, 4, 2)]);
        assert_eq!(framebuffer.pixels[0], 9);
    }

    #[test]
    fn coverage_query_tests_eight_pixel_columns_and_rows() {
        let mut queue = DrawQueue::new();
        queue
            .queue(op(BufferId::Shown, BufferId::Compose, 8, 4, 8, 4), 0)
            .unwrap();
        assert!(queue.overlap(Rect::new(8, 4, 1, 1), BufferId::Shown, BufferId::Compose));
        assert!(queue.overlap(Rect::new(15, 7, 1, 1), BufferId::Shown, BufferId::Compose));
        assert!(!queue.overlap(Rect::new(16, 4, 1, 1), BufferId::Shown, BufferId::Compose));
        assert!(!queue.overlap(Rect::new(0, 4, 1, 1), BufferId::Shown, BufferId::Compose));
        assert!(!queue.overlap(Rect::new(8, 8, 1, 1), BufferId::Shown, BufferId::Compose));
        assert!(!queue.overlap(
            Rect::new(8, 4, 1, 1),
            BufferId::Background,
            BufferId::Compose
        ));
    }

    #[test]
    fn enqueue_clips_ops_to_the_active_window() {
        let mut render = Render::new(10, 10);
        render.clip = Clip::corners(2, 3, 5, 6);
        render
            .enqueue(op(BufferId::Background, BufferId::Shown, 0, 0, 10, 10), 0)
            .unwrap();
        render
            .enqueue(op(BufferId::Shown, BufferId::Compose, 0, 0, 10, 10), 0)
            .unwrap();
        let mut framebuffer = crate::framebuffer::Framebuffer::new(10, 10, crate::palette::ZERO);
        render.flush(&DEFAULT_FLUSH_ORDER, &mut framebuffer);
        assert_eq!(framebuffer.dirty, vec![Rect::new(0, 3, 8, 4)]);
    }

    fn queued_ops(render: &Render) -> alloc::vec::Vec<DrawOp> {
        render
            .queue
            .buckets
            .iter()
            .flatten()
            .flat_map(|bucket| bucket.ops.iter().copied())
            .collect()
    }

    #[test]
    fn enqueue_expands_ops_to_eight_pixel_byte_columns() {
        let mut render = Render::new(16, 8);
        render
            .enqueue(op(BufferId::Shown, BufferId::Compose, 3, 2, 4, 5), 0)
            .unwrap();
        render
            .enqueue(op(BufferId::Shown, BufferId::Compose, 13, 0, 3, 1), 0)
            .unwrap();
        let mut ops = queued_ops(&render);
        ops.sort_by_key(|op| (op.rect.y, op.rect.x));
        assert_eq!(
            ops,
            vec![
                op(BufferId::Shown, BufferId::Compose, 8, 0, 8, 1),
                op(BufferId::Shown, BufferId::Compose, 0, 2, 8, 5),
            ]
        );
    }

    #[test]
    fn flush_clamps_quantized_ops_at_a_partial_byte_plane_edge() {
        let mut render = Render::new(10, 10);
        let mut framebuffer = crate::framebuffer::Framebuffer::new(10, 10, crate::palette::ZERO);
        fill_rect(
            render.buffers.get_mut(BufferId::Shown),
            10,
            10,
            &Clip::full(10, 10),
            Rect::new(8, 0, 2, 1),
            5,
        );
        render
            .enqueue(op(BufferId::Shown, BufferId::Compose, 9, 0, 1, 1), 0)
            .unwrap();
        render.flush(&DEFAULT_FLUSH_ORDER, &mut framebuffer);
        assert_eq!(framebuffer.pixels[8], 5);
        assert_eq!(framebuffer.pixels[9], 5);
        assert_eq!(framebuffer.dirty, vec![Rect::new(8, 0, 2, 1)]);

        fill_rect(
            render.buffers.get_mut(BufferId::Background),
            10,
            10,
            &Clip::full(10, 10),
            Rect::new(8, 1, 2, 1),
            7,
        );
        render
            .enqueue(op(BufferId::Background, BufferId::Shown, 9, 1, 1, 1), 0)
            .unwrap();
        render.flush(&DEFAULT_FLUSH_ORDER, &mut framebuffer);
        let shown = render.buffers.get(BufferId::Shown);
        assert_eq!(shown[10 + 8], 7);
        assert_eq!(shown[10 + 9], 7);
    }

    #[test]
    fn present_clamps_to_the_framebuffer_and_the_plane() {
        let mut render = Render::new(10, 10);
        fill_rect(
            render.buffers.get_mut(BufferId::Shown),
            10,
            10,
            &Clip::full(10, 10),
            Rect::new(0, 0, 10, 10),
            3,
        );

        let mut small = crate::framebuffer::Framebuffer::new(8, 5, crate::palette::ZERO);
        render
            .enqueue(op(BufferId::Shown, BufferId::Compose, 0, 0, 10, 10), 0)
            .unwrap();
        render.flush(&DEFAULT_FLUSH_ORDER, &mut small);
        assert_eq!(small.dirty, vec![Rect::new(0, 0, 8, 5)]);
        assert!(small.pixels.iter().all(|&pixel| pixel == 3));

        let mut large = crate::framebuffer::Framebuffer::new(20, 15, crate::palette::ZERO);
        render
            .enqueue(op(BufferId::Shown, BufferId::Compose, 0, 0, 10, 10), 0)
            .unwrap();
        render.flush(&DEFAULT_FLUSH_ORDER, &mut large);
        assert_eq!(large.dirty, vec![Rect::new(0, 0, 10, 10)]);
        assert_eq!(large.pixels[0], 3);
        assert_eq!(large.pixels[9 * 20 + 9], 3);
        assert_eq!(large.pixels[10], 0);
        assert_eq!(large.pixels[10 * 20], 0);
    }

    #[test]
    fn flush_clamps_to_the_actual_plane_and_framebuffer_lengths() {
        let mut render = Render::new(10, 10);
        let shown = &mut render.buffers.planes[BufferId::Shown.index()];
        for pixel in &mut shown[..50] {
            *pixel = 4;
        }
        shown.truncate(50);
        let mut framebuffer = crate::framebuffer::Framebuffer::new(10, 10, crate::palette::ZERO);
        framebuffer.pixels.truncate(30);
        render
            .enqueue(op(BufferId::Shown, BufferId::Compose, 0, 0, 10, 10), 0)
            .unwrap();
        render.flush(&DEFAULT_FLUSH_ORDER, &mut framebuffer);
        assert_eq!(framebuffer.dirty, vec![Rect::new(0, 0, 10, 3)]);
        assert!(framebuffer.pixels.iter().all(|&pixel| pixel == 4));
    }

    #[test]
    fn flush_with_negative_buffer_dimensions_is_a_no_op() {
        let mut render = Render::new(-4, 10);
        render
            .queue
            .queue(op(BufferId::Shown, BufferId::Compose, 0, 0, 8, 8), 0)
            .unwrap();
        render
            .queue
            .queue(op(BufferId::Background, BufferId::Shown, 0, 0, 8, 8), 0)
            .unwrap();
        let mut framebuffer = crate::framebuffer::Framebuffer::new(10, 10, crate::palette::ZERO);
        render.flush(&DEFAULT_FLUSH_ORDER, &mut framebuffer);
        assert!(framebuffer.dirty.is_empty());
        assert_eq!(render.queue.pending(), 0);
    }

    #[test]
    fn delayed_ops_are_excluded_from_overlap_until_aged() {
        let mut queue = DrawQueue::new();
        queue
            .queue(op(BufferId::Shown, BufferId::Compose, 0, 0, 8, 8), 1)
            .unwrap();
        assert!(!queue.overlap(Rect::new(0, 0, 1, 1), BufferId::Shown, BufferId::Compose));
        queue.age();
        assert!(queue.overlap(Rect::new(0, 0, 1, 1), BufferId::Shown, BufferId::Compose));
    }

    #[test]
    fn flush_order_matches_the_shipped_table() {
        assert_eq!(
            DEFAULT_FLUSH_ORDER,
            [
                (BufferId::Shown, BufferId::Compose),
                (BufferId::Background, BufferId::Shown),
                (BufferId::Compose, BufferId::Background),
                (BufferId::Compose, BufferId::Shown),
                (BufferId::Shown, BufferId::Background),
                (BufferId::Background, BufferId::Compose),
            ]
        );
    }

    #[test]
    fn flush_walks_background_copy_after_the_shown_present() {
        let mut render = Render::new(4, 2);
        fill_rect(
            render.buffers.get_mut(BufferId::Background),
            4,
            2,
            &Clip::full(4, 2),
            Rect::new(0, 0, 4, 2),
            6,
        );
        fill_rect(
            render.buffers.get_mut(BufferId::Shown),
            4,
            2,
            &Clip::full(4, 2),
            Rect::new(0, 0, 4, 2),
            1,
        );
        render
            .enqueue(op(BufferId::Background, BufferId::Shown, 0, 0, 4, 2), 0)
            .unwrap();
        render
            .enqueue(op(BufferId::Shown, BufferId::Compose, 0, 0, 4, 2), 0)
            .unwrap();
        let mut framebuffer = crate::framebuffer::Framebuffer::new(4, 2, crate::palette::ZERO);
        render.flush(&DEFAULT_FLUSH_ORDER, &mut framebuffer);
        assert!(framebuffer.pixels.iter().all(|&pixel| pixel == 1));
        let shown = render.buffers.get(BufferId::Shown);
        assert!(shown.iter().all(|&pixel| pixel == 6));
    }

    #[test]
    fn flush_covers_pairs_absent_from_an_incomplete_table() {
        let mut render = Render::new(4, 2);
        let clip = Clip::full(4, 2);
        fill_rect(
            render.buffers.get_mut(BufferId::Compose),
            4,
            2,
            &clip,
            Rect::new(0, 0, 4, 2),
            3,
        );
        render
            .enqueue(op(BufferId::Compose, BufferId::Shown, 0, 0, 4, 2), 0)
            .unwrap();
        let mut framebuffer = crate::framebuffer::Framebuffer::new(4, 2, crate::palette::ZERO);
        render.flush(&DEFAULT_FLUSH_ORDER, &mut framebuffer);
        assert!(render.buffers.get(BufferId::Shown).iter().all(|&p| p == 3));
        assert_eq!(render.queue.pending(), 0);

        fill_rect(
            render.buffers.get_mut(BufferId::Shown),
            4,
            2,
            &clip,
            Rect::new(0, 0, 4, 2),
            4,
        );
        render
            .enqueue(op(BufferId::Shown, BufferId::Background, 0, 0, 4, 2), 0)
            .unwrap();
        render.flush(&DEFAULT_FLUSH_ORDER, &mut framebuffer);
        assert!(render
            .buffers
            .get(BufferId::Background)
            .iter()
            .all(|&p| p == 4));
        assert_eq!(render.queue.pending(), 0);

        fill_rect(
            render.buffers.get_mut(BufferId::Compose),
            4,
            2,
            &clip,
            Rect::new(0, 0, 4, 2),
            5,
        );
        render
            .enqueue(op(BufferId::Compose, BufferId::Background, 0, 0, 4, 2), 0)
            .unwrap();
        render.flush(&DEFAULT_FLUSH_ORDER, &mut framebuffer);
        assert!(render
            .buffers
            .get(BufferId::Background)
            .iter()
            .all(|&p| p == 5));
        assert_eq!(render.queue.pending(), 0);
    }

    #[test]
    fn compose_present_reads_the_shown_plane_regardless_of_op_source() {
        let mut render = Render::new(4, 2);
        let clip = Clip::full(4, 2);
        fill_rect(
            render.buffers.get_mut(BufferId::Background),
            4,
            2,
            &clip,
            Rect::new(0, 0, 4, 2),
            3,
        );
        fill_rect(
            render.buffers.get_mut(BufferId::Shown),
            4,
            2,
            &clip,
            Rect::new(0, 0, 4, 2),
            9,
        );
        fill_rect(
            render.buffers.get_mut(BufferId::Compose),
            4,
            2,
            &clip,
            Rect::new(0, 0, 4, 2),
            5,
        );
        render
            .enqueue(op(BufferId::Background, BufferId::Compose, 0, 0, 4, 2), 0)
            .unwrap();
        let mut framebuffer = crate::framebuffer::Framebuffer::new(4, 2, crate::palette::ZERO);
        render.flush(&DEFAULT_FLUSH_ORDER, &mut framebuffer);
        assert!(framebuffer.pixels.iter().all(|&pixel| pixel == 9));
        assert_eq!(framebuffer.dirty, vec![Rect::new(0, 0, 4, 2)]);
        assert_eq!(render.queue.pending(), 0);
    }

    #[test]
    fn delay_two_becomes_eligible_after_two_age_passes() {
        let mut queue = DrawQueue::new();
        queue
            .queue(op(BufferId::Shown, BufferId::Compose, 0, 0, 8, 8), 2)
            .unwrap();
        queue.age();
        assert!(!queue.overlap(Rect::new(0, 0, 1, 1), BufferId::Shown, BufferId::Compose));
        queue.age();
        assert!(queue.overlap(Rect::new(0, 0, 1, 1), BufferId::Shown, BufferId::Compose));
    }

    #[test]
    fn delay_field_is_sixteen_bits_and_aging_wraps() {
        let mut queue = DrawQueue::new();
        queue
            .queue(op(BufferId::Shown, BufferId::Compose, 0, 0, 8, 8), 300)
            .unwrap();
        queue.age();
        assert!(!queue.overlap(Rect::new(0, 0, 1, 1), BufferId::Shown, BufferId::Compose));
        for _ in 0..299 {
            queue.age();
        }
        assert!(queue.overlap(Rect::new(0, 0, 1, 1), BufferId::Shown, BufferId::Compose));

        let mut queue = DrawQueue::new();
        queue
            .queue(op(BufferId::Background, BufferId::Shown, 0, 0, 8, 8), 0)
            .unwrap();
        assert!(queue.overlap(Rect::new(0, 0, 1, 1), BufferId::Background, BufferId::Shown));
        queue.age();
        assert!(!queue.overlap(Rect::new(0, 0, 1, 1), BufferId::Background, BufferId::Shown));
        for _ in 0..65535 {
            queue.age();
        }
        assert!(queue.overlap(Rect::new(0, 0, 1, 1), BufferId::Background, BufferId::Shown));
    }
}
