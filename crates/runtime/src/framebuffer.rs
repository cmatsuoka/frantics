//! The indexed canvas the runtime draws into and presents to the host.
//! Pixels hold palette indices; presenters expand dirty rectangles to RGBA.

use alloc::vec;
use alloc::vec::Vec;

use crate::dirty::{merge_dirty, Rect};
use crate::palette::Palette;

pub const CANVAS_WIDTH: u16 = 640;
pub const CANVAS_HEIGHT: u16 = 480;

/// Indexed framebuffer plus the set of dirty rectangles since the last clear.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Framebuffer {
    pub width: u16,
    pub height: u16,
    pub pixels: Vec<u8>,
    pub palette: Palette,
    /// Dirty regions accumulated by [`Framebuffer::mark_dirty`]; overlapping
    /// and adjacent rects are merged so the list stays small.
    pub dirty: Vec<Rect>,
    /// Incremented on every dirty mark; lets hosts skip redraws cheaply.
    pub generation: u32,
}

impl Framebuffer {
    pub fn new(width: u16, height: u16, palette: Palette) -> Self {
        let pixels = vec![0; width as usize * height as usize];
        Self {
            width,
            height,
            pixels,
            palette,
            dirty: Vec::new(),
            generation: 0,
        }
    }

    pub fn canvas(palette: Palette) -> Self {
        Self::new(CANVAS_WIDTH, CANVAS_HEIGHT, palette)
    }

    pub fn bounds(&self) -> Rect {
        Rect::new(0, 0, self.width as i32, self.height as i32)
    }

    pub fn index(&self, x: i32, y: i32) -> Option<usize> {
        if x < 0 || y < 0 || x >= self.width as i32 || y >= self.height as i32 {
            None
        } else {
            Some(y as usize * self.width as usize + x as usize)
        }
    }

    pub fn mark_dirty(&mut self, rect: Rect) {
        let bounds = self.bounds();
        merge_dirty(&mut self.dirty, rect, bounds);
        self.generation = self.generation.wrapping_add(1);
    }

    pub fn dirty_clear(&mut self) {
        self.dirty.clear();
    }
}
