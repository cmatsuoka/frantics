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

pub const BUCKET_SLOTS: usize = 20;
pub const MODE_PRESENT: u8 = 1;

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

pub const DEFAULT_FLUSH_ORDER: [(BufferId, BufferId); 3] = [
    (BufferId::Background, BufferId::Shown),
    (BufferId::Shown, BufferId::Compose),
    (BufferId::Background, BufferId::Compose),
];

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

    pub fn copy(&mut self, source: BufferId, dest: BufferId, rect: Rect) {
        if source == dest {
            return;
        }
        let width = self.width;
        let source = source.index();
        let dest = dest.index();
        if source < dest {
            let (low, high) = self.planes.split_at_mut(dest);
            copy_buffer(&low[source], &mut high[0], width, rect);
        } else {
            let (low, high) = self.planes.split_at_mut(source);
            copy_buffer(&high[0], &mut low[dest], width, rect);
        }
    }
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct DrawOp {
    pub rect: Rect,
    pub source: BufferId,
    pub dest: BufferId,
    pub mode: u8,
}

#[derive(Clone, Debug)]
struct Bucket {
    source: BufferId,
    dest: BufferId,
    delay: u8,
    ops: alloc::vec::Vec<DrawOp>,
}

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

    pub fn queue(&mut self, op: DrawOp, delay: u8) -> Result<(), crate::error::Error> {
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

    pub fn age(&mut self) {
        for bucket in self.buckets.iter_mut().flatten() {
            bucket.delay = bucket.delay.saturating_sub(1);
        }
    }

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

    pub fn enqueue(&mut self, op: DrawOp, delay: u8) -> Result<(), crate::error::Error> {
        let Some(rect) = self
            .clip
            .clamp(op.rect, self.buffers.width, self.buffers.height)
        else {
            return Ok(());
        };
        self.queue.queue(DrawOp { rect, ..op }, delay)
    }

    pub fn flush(
        &mut self,
        order: &[(BufferId, BufferId)],
        framebuffer: &mut crate::framebuffer::Framebuffer,
    ) {
        for &(source, dest) in order {
            let ops = self.queue.take_ready(source, dest);
            for op in ops {
                if dest == BufferId::Compose {
                    self.present(source, op.rect, framebuffer);
                } else {
                    self.buffers.copy(source, dest, op.rect);
                }
            }
        }
        self.queue.age();
    }

    fn present(
        &self,
        source: BufferId,
        rect: Rect,
        framebuffer: &mut crate::framebuffer::Framebuffer,
    ) {
        let width = self.buffers.width;
        let fb_width = framebuffer.width as i32;
        let fb_height = framebuffer.height as i32;
        let Some(target) = rect.intersect(&Rect::new(0, 0, fb_width, fb_height)) else {
            return;
        };
        let plane = self.buffers.get(source);
        for y in target.y..target.bottom() {
            let src_row = y as usize * width as usize;
            let dst_row = y as usize * fb_width as usize;
            for x in target.x..target.right() {
                framebuffer.pixels[dst_row + x as usize] = plane[src_row + x as usize] & PIXEL_MASK;
            }
        }
        framebuffer.mark_dirty(target);
    }
}

fn copy_buffer(src: &[u8], dst: &mut [u8], width: i32, rect: Rect) {
    for y in rect.y..rect.bottom() {
        let row = y as usize * width as usize;
        for x in rect.x..rect.right() {
            dst[row + x as usize] = src[row + x as usize] & PIXEL_MASK;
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
        assert_eq!(pixels[1 * 10], 7);
        assert_eq!(pixels[2 * 10], 7);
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
        for delay in 0..BUCKET_SLOTS as u8 {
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
    fn flush_copies_then_presents_and_marks_dirty() {
        let mut render = Render::new(8, 4);
        fill_rect(
            render.buffers.get_mut(BufferId::Background),
            8,
            4,
            &Clip::full(8, 4),
            Rect::new(0, 0, 8, 4),
            6,
        );
        render
            .enqueue(op(BufferId::Background, BufferId::Shown, 0, 0, 8, 4), 0)
            .unwrap();
        render
            .enqueue(op(BufferId::Shown, BufferId::Compose, 0, 0, 8, 4), 0)
            .unwrap();
        let mut framebuffer = crate::framebuffer::Framebuffer::new(8, 4, crate::palette::ZERO);
        render.flush(&DEFAULT_FLUSH_ORDER, &mut framebuffer);
        assert!(framebuffer.pixels.iter().all(|&pixel| pixel == 6));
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
        assert_eq!(framebuffer.dirty, vec![Rect::new(2, 3, 4, 4)]);
    }
}
