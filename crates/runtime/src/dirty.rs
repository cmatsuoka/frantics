//! Rectangle geometry and dirty-rect tracking for the framebuffer. All spans
//! saturate rather than overflow so hostile coordinates cannot panic.

use alloc::vec::Vec;

/// Axis-aligned rectangle in pixel coordinates; empty when `w` or `h` is <= 0.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

impl Rect {
    pub const fn new(x: i32, y: i32, w: i32, h: i32) -> Self {
        Self { x, y, w, h }
    }

    pub const fn is_empty(&self) -> bool {
        self.w <= 0 || self.h <= 0
    }

    pub const fn right(&self) -> i32 {
        self.x.saturating_add(self.w)
    }

    pub const fn bottom(&self) -> i32 {
        self.y.saturating_add(self.h)
    }

    pub fn intersect(&self, other: &Rect) -> Option<Rect> {
        if self.is_empty() || other.is_empty() {
            return None;
        }
        let x = if self.x > other.x { self.x } else { other.x };
        let y = if self.y > other.y { self.y } else { other.y };
        let right = if self.right() < other.right() {
            self.right()
        } else {
            other.right()
        };
        let bottom = if self.bottom() < other.bottom() {
            self.bottom()
        } else {
            other.bottom()
        };
        if right <= x || bottom <= y {
            None
        } else {
            Some(Rect::new(
                x,
                y,
                right.saturating_sub(x),
                bottom.saturating_sub(y),
            ))
        }
    }

    pub fn union(&self, other: &Rect) -> Rect {
        let x = if self.x < other.x { self.x } else { other.x };
        let y = if self.y < other.y { self.y } else { other.y };
        let right = if self.right() > other.right() {
            self.right()
        } else {
            other.right()
        };
        let bottom = if self.bottom() > other.bottom() {
            self.bottom()
        } else {
            other.bottom()
        };
        Rect::new(x, y, right.saturating_sub(x), bottom.saturating_sub(y))
    }

    /// True when the rects overlap *or share an edge*; adjacency matters so
    /// neighboring dirty regions coalesce into one blit.
    pub fn touches_or_overlaps(&self, other: &Rect) -> bool {
        if self.is_empty() || other.is_empty() {
            return false;
        }
        other.x <= self.right()
            && self.x <= other.right()
            && other.y <= self.bottom()
            && self.y <= other.bottom()
    }
}

pub fn clip_rect(rect: Rect, bounds: Rect) -> Option<Rect> {
    rect.intersect(&bounds)
}

/// Clip `rect` to `bounds` and fold it into `dirty`, merging with every
/// touching or overlapping entry. Unions can expose fresh overlaps, so the
/// scan repeats until the list stabilizes.
pub fn merge_dirty(dirty: &mut Vec<Rect>, rect: Rect, bounds: Rect) {
    let Some(mut merged) = clip_rect(rect, bounds) else {
        return;
    };
    loop {
        let mut changed = false;
        let mut i = 0;
        while i < dirty.len() {
            if dirty[i].touches_or_overlaps(&merged) {
                merged = merged.union(&dirty[i]);
                dirty.swap_remove(i);
                changed = true;
            } else {
                i += 1;
            }
        }
        if !changed {
            break;
        }
    }
    dirty.push(merged);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clip_and_intersect() {
        let bounds = Rect::new(0, 0, 640, 480);
        assert_eq!(
            clip_rect(Rect::new(-4, 10, 10, 5), bounds),
            Some(Rect::new(0, 10, 6, 5))
        );
        assert_eq!(clip_rect(Rect::new(640, 0, 4, 4), bounds), None);
        assert_eq!(
            Rect::new(0, 0, 10, 10).intersect(&Rect::new(5, 5, 10, 10)),
            Some(Rect::new(5, 5, 5, 5))
        );
    }

    #[test]
    fn merges_overlapping_and_adjacent_only() {
        let bounds = Rect::new(0, 0, 100, 100);
        let mut dirty = Vec::new();
        merge_dirty(&mut dirty, Rect::new(0, 0, 10, 10), bounds);
        merge_dirty(&mut dirty, Rect::new(10, 0, 10, 10), bounds);
        assert_eq!(dirty, alloc::vec![Rect::new(0, 0, 20, 10)]);
        merge_dirty(&mut dirty, Rect::new(30, 0, 10, 10), bounds);
        assert_eq!(dirty.len(), 2);
        merge_dirty(&mut dirty, Rect::new(15, 0, 20, 10), bounds);
        assert_eq!(dirty, alloc::vec![Rect::new(0, 0, 40, 10)]);
    }

    #[test]
    fn union_saturates_overflowing_spans() {
        let a = Rect::new(i32::MIN, 0, 1, 1);
        let b = Rect::new(0, 0, i32::MAX, 1);
        assert_eq!(a.union(&b), Rect::new(i32::MIN, 0, i32::MAX, 1));
        let c = Rect::new(-2, 0, 2, 1);
        let d = Rect::new(0, 0, i32::MAX, 1);
        assert_eq!(c.union(&d), Rect::new(-2, 0, i32::MAX, 1));
    }
}
