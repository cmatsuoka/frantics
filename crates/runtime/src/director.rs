//! Show director: glues the scheduler, ambient scene engine, gag engine,
//! and render pipeline into one `Runtime` that advances on host time. A
//! host calls `init` once, then `tick` per frame; each due timer tick runs
//! one director step.

use alloc::string::String;
use alloc::vec::Vec;

use antics_assets::bmp::{BitmapSet, Frame};

use crate::ads::GagRegistry;
use crate::ambient::{
    blit_raw, enqueue_copy, enqueue_present, Ambient, SceneBuildOutcome, SceneLayout, SceneModes,
};
use crate::dirty::Rect;
use crate::error::Error;
use crate::framebuffer::{self, Framebuffer};
use crate::host::{self, AssetSource};
use crate::palette;
use crate::render::{self, BlitFlags, BufferId, DrawOp, Render, MODE_PRESENT};
use crate::resource;
use crate::scene;
use crate::schedule::{Scheduler, MASK_ALL};
use crate::settings::Settings;
use crate::sound::SoundQueue;
use crate::time::{self, ActorSink, Master, MASTER_PERIOD_MS, TIMER_PERIOD_MS};
use crate::ttm::{Layer, TtmHost};
use antics_assets::tables::{
    parse_sting_sound, TAG_STING_SOUND, AmbientTables, Recipe, Tables, WipeEntry,
};

/// Actor slot driven by the 16 ms master clock.
const MASTER_SLOT: usize = 0;
/// Actor slot driven by the 50 ms director timer; each fire is one show step.
const DIRECTOR_SLOT: usize = 1;
/// Record type id that changes scene and band only, with no gag.
const BARE_SCENE_CHANGE: u8 = 0xFF;
/// Cooldown floor and random range applied after a bare scene change.
const COOLDOWN_MIN: u16 = 180;
const COOLDOWN_RANGE: u16 = 240;
/// Startup image hold before the first show rebuild (see `tick`).
const INTRO_HOLD_MS: u32 = 3_000;

/// Sound slot the sting plays when the pack carries no sting section; an
/// explicit section value of 0 still disables the sting.
const STING_SOUND_ID: u8 = 25;

/// Top-level runtime: owns every subsystem and advances the show on host
/// time. Build with `new`, load assets with `init`, then drive with `tick`.
pub struct Runtime {
    settings: Settings,
    tables: Option<Tables>,
    scheduler: Scheduler,
    ambient: Ambient,
    render: Render,
    framebuffer: Framebuffer,
    master: Master,
    clock: time::Clock,
    sounds: SoundQueue,
    gag_registry: GagRegistry,
    cache: resource::ResourceCache,
    wipe_objects: Option<BitmapSet>,
    sting_sound: u8,
    ran_playlist: bool,
    rebuilds: u32,
    steps: u32,
    intro_started: u32,
    intro_hold_ms: u32,
    #[cfg(test)]
    wipe_draws: u32,
}

/// Bridges gag-script draw requests to the render pipeline, framebuffer,
/// asset cache, and sound queue; implements the TTM engine's host hooks.
struct DirectorHost<'a> {
    source: &'a dyn AssetSource,
    render: &'a mut Render,
    framebuffer: &'a mut Framebuffer,
    cache: &'a mut resource::ResourceCache,
    sounds: &'a mut SoundQueue,
}

impl TtmHost for DirectorHost<'_> {
    fn load_backdrop(&mut self, name: &[u8]) -> bool {
        let Ok(name) = core::str::from_utf8(name) else {
            return false;
        };
        let scr = match self.cache.scene(self.source, name) {
            Ok(scr) => scr,
            Err(_) => return false,
        };
        scene::compose_backdrop(self.render, self.framebuffer, scr).is_ok()
    }

    fn load_bitmap(&mut self, name: &[u8]) -> Option<BitmapSet> {
        let Ok(name) = core::str::from_utf8(name) else {
            return None;
        };
        resource::load_bitmap(self.source, name).ok()
    }

    fn load_palette(&mut self, name: &[u8]) -> Option<palette::Palette> {
        let Ok(name) = core::str::from_utf8(name) else {
            return None;
        };
        resource::load_palette(self.source, name).ok()
    }

    fn publish_palette(&mut self, palette: palette::Palette) {
        self.framebuffer.palette = palette;
    }

    fn play_sound(&mut self, id: u16) {
        if id <= u8::MAX as u16 {
            self.sounds.play(id as u8);
        }
    }

    fn present_rect(&mut self, rect: Rect) {
        let _ = self.render.enqueue(
            DrawOp {
                rect,
                source: BufferId::Shown,
                dest: BufferId::Compose,
                mode: MODE_PRESENT,
            },
            0,
        );
    }

    fn default_blit(&mut self, rect: Rect, restore: bool) {
        let _ = enqueue_present(self.render, rect);
        let _ = self.render.enqueue(
            DrawOp {
                rect,
                source: BufferId::Shown,
                dest: BufferId::Compose,
                mode: MODE_PRESENT,
            },
            1,
        );
        if restore {
            let _ = enqueue_copy(self.render, rect, BufferId::Background, BufferId::Shown);
        }
    }

    fn blit_frame(&mut self, frame: &Frame, x: i32, y: i32, flags: BlitFlags) -> Option<Rect> {
        blit_raw(self.render, BufferId::Shown, frame, x, y, flags)
    }

    fn blit_frame_scaled(
        &mut self,
        frame: &Frame,
        x: i32,
        y: i32,
        w: i32,
        h: i32,
        flags: BlitFlags,
    ) -> Option<Rect> {
        // Nearest-neighbor sampling with optional mirroring; transparent
        // source pixels leave the destination untouched.
        let fw = i32::from(frame.width);
        let fh = i32::from(frame.height);
        if fw <= 0 || fh <= 0 || w <= 0 || h <= 0 {
            return None;
        }
        if frame.pixels.len() != usize::from(frame.width) * usize::from(frame.height) {
            return None;
        }
        let width = self.render.buffers.width;
        let height = self.render.buffers.height;
        let clip = self.render.clip;
        let rect = clip.clamp(Rect::new(x, y, w, h), width, height)?;
        let mut touched = false;
        for py in rect.y..rect.bottom() {
            let ly = py - y;
            let sy = (ly as i64 * fh as i64 / h as i64) as i32;
            let sy = if flags.mirror_y { fh - 1 - sy } else { sy };
            if sy < 0 || sy >= fh {
                continue;
            }
            for px in rect.x..rect.right() {
                let lx = px - x;
                let sx = (lx as i64 * fw as i64 / w as i64) as i32;
                let sx = if flags.mirror_x { fw - 1 - sx } else { sx };
                if sx < 0 || sx >= fw {
                    continue;
                }
                let color = frame.pixels[(sy * fw + sx) as usize] & 0x0F;
                if color == 0 {
                    continue;
                }
                let index = py as usize * width as usize + px as usize;
                self.render.buffers.get_mut(BufferId::Shown)[index] = color;
                touched = true;
            }
        }
        if touched {
            Some(rect)
        } else {
            None
        }
    }

    fn draw_pixel(&mut self, x: i32, y: i32, color: u8) {
        if let Some(rect) = self.paint_pixels([(x, y)], color) {
            self.present_shape(rect);
        }
    }

    fn draw_line(&mut self, x0: i32, y0: i32, x1: i32, y1: i32, color: u8) {
        let mut points = Vec::new();
        let dx = (x1 - x0).abs();
        let dy = -(y1 - y0).abs();
        let sx = if x0 < x1 { 1 } else { -1 };
        let sy = if y0 < y1 { 1 } else { -1 };
        let mut err = dx + dy;
        let (mut x, mut y) = (x0, y0);
        loop {
            points.push((x, y));
            if x == x1 && y == y1 {
                break;
            }
            let e2 = 2 * err;
            if e2 >= dy {
                err += dy;
                x += sx;
            }
            if e2 <= dx {
                err += dx;
                y += sy;
            }
        }
        if !points.is_empty() {
            if let Some(rect) = self.paint_pixels(points, color) {
                self.present_shape(rect);
            }
        }
    }

    fn draw_rect(&mut self, rect: Rect, color: u8, filled: bool, fill_color: u8) {
        let width = self.render.buffers.width;
        let height = self.render.buffers.height;
        let clip = self.render.clip;
        let mut touched: Option<Rect> = None;
        let mut paint = |rect: Rect, color: u8| {
            if let Some(part) = render::fill_rect(
                self.render.buffers.get_mut(BufferId::Shown),
                width,
                height,
                &clip,
                rect,
                color,
            ) {
                touched = Some(match touched {
                    Some(prev) => Rect::new(
                        prev.x.min(part.x),
                        prev.y.min(part.y),
                        prev.right().max(part.right()) - prev.x.min(part.x),
                        prev.bottom().max(part.bottom()) - prev.y.min(part.y),
                    ),
                    None => part,
                });
            }
        };
        if filled {
            paint(rect, fill_color);
        } else {
            let one = 1;
            paint(Rect::new(rect.x, rect.y, rect.w, one), color);
            paint(Rect::new(rect.x, rect.bottom() - one, rect.w, one), color);
            paint(Rect::new(rect.x, rect.y, one, rect.h), color);
            paint(Rect::new(rect.right() - one, rect.y, one, rect.h), color);
        }
        if let Some(rect) = touched {
            self.present_shape(rect);
        }
    }

    fn draw_ellipse(
        &mut self,
        cx: i32,
        cy: i32,
        radius: i32,
        color: u8,
        filled: bool,
        fill_color: u8,
    ) {
        if radius < 0 {
            return;
        }
        let points = ellipse_points(cx, cy, radius, filled);
        if let Some(rect) = self.paint_pixels(points, if filled { fill_color } else { color }) {
            self.present_shape(rect);
        }
    }

    fn copy_layers(&mut self, rect: Rect, source: Layer, dest: Layer) {
        let source = match source {
            Layer::Compose => BufferId::Compose,
            Layer::Shown => BufferId::Shown,
            Layer::Background => BufferId::Background,
        };
        let dest = match dest {
            Layer::Compose => BufferId::Compose,
            Layer::Shown => BufferId::Shown,
            Layer::Background => BufferId::Background,
        };
        self.render.buffers.copy(source, dest, rect);
    }

    fn refresh_full(&mut self) {
        self.present_rect(Rect::new(0, 0, framebuffer::CANVAS_WIDTH as i32, framebuffer::CANVAS_HEIGHT as i32));
    }

    fn set_clip(&mut self, left: i32, top: i32, right: i32, bottom: i32) {
        self.render.clip.set_corners(left, top, right, bottom);
    }

    fn capture_region(&mut self, rect: Rect) -> Option<Vec<u8>> {
        let width = self.render.buffers.width;
        let height = self.render.buffers.height;
        let clipped = rect.intersect(&Rect::new(0, 0, width, height))?;
        let surface = self.render.buffers.get(BufferId::Shown);
        let mut pixels = Vec::with_capacity((clipped.w * clipped.h) as usize);
        for y in clipped.y..clipped.bottom() {
            let start = y as usize * width as usize + clipped.x as usize;
            pixels.extend_from_slice(&surface[start..start + clipped.w as usize]);
        }
        Some(pixels)
    }

    fn restore_region(&mut self, rect: Rect, pixels: &[u8]) {
        let width = self.render.buffers.width;
        let height = self.render.buffers.height;
        let Some(clipped) = rect.intersect(&Rect::new(0, 0, width, height)) else {
            return;
        };
        if pixels.len() < (clipped.w * clipped.h) as usize {
            return;
        }
        // No framebuffer dirty marking: the caller presents right after,
        // and flush marks dirty when it copies Shown into the framebuffer.
        let surface = self.render.buffers.get_mut(BufferId::Shown);
        for y in 0..clipped.h {
            let dst = (clipped.y + y) as usize * width as usize + clipped.x as usize;
            let src = y as usize * clipped.w as usize;
            surface[dst..dst + clipped.w as usize]
                .copy_from_slice(&pixels[src..src + clipped.w as usize]);
        }
    }
}

impl<'a> DirectorHost<'a> {
    fn paint_pixels(&mut self, points: impl IntoIterator<Item = (i32, i32)>, color: u8) -> Option<Rect> {
        let width = self.render.buffers.width;
        let height = self.render.buffers.height;
        let clip = self.render.clip;
        let mut touched: Option<(i32, i32, i32, i32)> = None;
        let color = color & 0x0F;
        let surface = self.render.buffers.get_mut(BufferId::Shown);
        for (x, y) in points {
            let point = Rect::new(x, y, 1, 1);
            let Some(clipped) = clip.clamp(point, width, height) else {
                continue;
            };
            if clipped.w == 0 || clipped.h == 0 {
                continue;
            }
            let index = clipped.y as usize * width as usize + clipped.x as usize;
            surface[index] = color;
            touched = Some(match touched {
                Some((x0, y0, x1, y1)) => {
                    (x0.min(clipped.x), y0.min(clipped.y), x1.max(clipped.x), y1.max(clipped.y))
                }
                None => (clipped.x, clipped.y, clipped.x, clipped.y),
            });
        }
        touched.map(|(x0, y0, x1, y1)| Rect::new(x0, y0, x1 - x0 + 1, y1 - y0 + 1))
    }

    fn present_shape(&mut self, rect: Rect) {
        let _ = self.render.enqueue(
            DrawOp {
                rect,
                source: BufferId::Shown,
                dest: BufferId::Compose,
                mode: MODE_PRESENT,
            },
            0,
        );
    }
}

fn isqrt(value: i64) -> i64 {
    debug_assert!(value >= 0);
    let mut remainder = value;
    let mut result = 0i64;
    let mut bit = 1i64 << 62;
    while bit > remainder {
        bit >>= 2;
    }
    while bit != 0 {
        if remainder >= result + bit {
            remainder -= result + bit;
            result = (result >> 1) + bit;
        } else {
            result >>= 1;
        }
        bit >>= 2;
    }
    result
}

/// Rasterizes a circle as a point list: filled disks fill every row;
/// outlines add a transposed pass so the top and bottom stay closed.
fn ellipse_points(cx: i32, cy: i32, radius: i32, filled: bool) -> Vec<(i32, i32)> {
    let mut points = Vec::new();
    if radius < 0 {
        return points;
    }
    let r2 = radius as i64 * radius as i64;
    for dy in -radius..=radius {
        let dx = isqrt(r2 - dy as i64 * dy as i64) as i32;
        if filled {
            for px in cx - dx..=cx + dx {
                points.push((px, cy + dy));
            }
        } else {
            points.push((cx - dx, cy + dy));
            points.push((cx + dx, cy + dy));
        }
    }
    if !filled {
        // Transposed pass: near the top/bottom the row pass jumps several
        // pixels sideways; column extrema keep the outline closed there.
        for dx in -radius..=radius {
            let dy = isqrt(r2 - dx as i64 * dx as i64) as i32;
            points.push((cx + dx, cy - dy));
            points.push((cx + dx, cy + dy));
        }
    }
    points
}

/// Maps actor-clock slots to master ticks and director steps.
struct Driver<'a> {
    master: &'a mut Master,
    steps: u32,
}

impl ActorSink for Driver<'_> {
    fn fire(&mut self, slot: usize) {
        match slot {
            MASTER_SLOT => self.master.fire(),
            DIRECTOR_SLOT => self.steps = self.steps.wrapping_add(1),
            _ => {}
        }
    }
}

impl Runtime {
    /// Builds an idle runtime from settings. The content subsystems start
    /// empty and are rebuilt at `init` from the tables injected through
    /// `set_tables`, which also derives the gag registry from the pack's
    /// record list.
    pub fn new(settings: Settings) -> Result<Self, Error> {
        let scheduler = Scheduler::empty();
        let ambient = Ambient::empty();
        let gag_registry = GagRegistry::empty();
        let sounds = SoundQueue::new(settings.sounds);
        Ok(Self {
            settings,
            tables: None,
            scheduler,
            ambient,
            render: Render::new(
                framebuffer::CANVAS_WIDTH as i32,
                framebuffer::CANVAS_HEIGHT as i32,
            ),
            framebuffer: Framebuffer::canvas(palette::ZERO),
            master: Master::default(),
            clock: time::Clock::new(0),
            sounds,
            gag_registry,
            cache: resource::ResourceCache::new(),
            wipe_objects: None,
            sting_sound: 0,
            ran_playlist: false,
            rebuilds: 0,
            steps: 0,
            intro_started: 0,
            intro_hold_ms: INTRO_HOLD_MS,
            #[cfg(test)]
            wipe_draws: 0,
        })
    }

    /// Applies pack-resolved content tables before `init`; the shell parses
    /// and merges the pack blob and hands over the result.
    pub fn set_tables(&mut self, tables: Tables) {
        self.tables = Some(tables);
    }

    /// Runs the startup sequence: palette install, intro background, clock
    /// and actor registration, the sprite-table preload (the scene build's
    /// first call preloads only), and the wipe object table load.
    pub fn init(&mut self, source: &dyn AssetSource, wall: &dyn host::Clock) -> Result<(), Error> {
        let tables = match &self.tables {
            Some(tables) => tables.clone(),
            None => return Err(Error::InvalidTables),
        };
        let names = crate::names::resolve(&tables, source)?;
        let dims = resource::frame_dims(source, &names.shared)?;
        let ambient_defaults = crate::derive::ambient_defaults(&tables, &dims)?;
        self.scheduler = Scheduler::new(&tables)?;
        self.ambient = Ambient::new(
            AmbientTables::from_tables(&tables, ambient_defaults)?,
            names.clone(),
        );
        self.gag_registry = GagRegistry::from_tables_or_derive(&tables, source)?;
        self.sting_sound = tables
            .section(TAG_STING_SOUND)
            .map(parse_sting_sound)
            .transpose()?
            .unwrap_or(STING_SOUND_ID);
        if self.scheduler.tables().recipes().iter().any(|recipe| {
            recipe.type_id != 0x00
                && recipe.type_id != BARE_SCENE_CHANGE
                && !self
                    .gag_registry
                    .entries()
                    .iter()
                    .any(|entry| entry.id == u16::from(recipe.type_id))
        }) {
            return Err(Error::InvalidTables);
        }
        if self.settings.sounds {
            for id in 1..=25u8 {
                if source.wave(id).is_some() {
                    self.sounds.set_loaded(id, true);
                }
            }
        }
        self.framebuffer.palette = resource::load_palette(source, &names.palette)?;
        let intro = resource::load_scene(source, &names.intro)?;
        scene::compose_backdrop(&mut self.render, &mut self.framebuffer, &intro)?;
        self.render
            .flush(&render::DEFAULT_FLUSH_ORDER, &mut self.framebuffer);
        self.clock = time::Clock::new(wall.now_ms());
        self.intro_started = wall.now_ms();
        self.clock.set_actor(MASTER_SLOT, MASTER_PERIOD_MS);
        self.clock.set_actor(DIRECTOR_SLOT, TIMER_PERIOD_MS);
        self.ambient.scene_build(
            source,
            &self.settings,
            0,
            0,
            self.scheduler.rng_mut(),
            &mut self.render,
            &mut self.framebuffer,
            &mut self.master,
        )?;
        self.wipe_objects = Some(resource::load_bitmap(source, &names.walk_objects)?);
        Ok(())
    }

    /// Advances the actor clock to the host's current time and runs every
    /// due director step. Returns bit 0 set when the framebuffer holds
    /// unpresented dirty rectangles.
    pub fn tick(&mut self, source: &dyn AssetSource, wall: &dyn host::Clock) -> Result<u32, Error> {
        let steps = {
            let mut driver = Driver {
                master: &mut self.master,
                steps: 0,
            };
            self.clock.advance(wall.now_ms(), &mut driver);
            driver.steps
        };
        // Intentional deviation: current hosts tick far faster than the
        // show's intended cadence, so the startup image would be replaced
        // before it could be read. The show's first rebuild is held back
        // for a few seconds (the clock still advances, so no catch-up
        // burst follows).
        let held = wall.now_ms().wrapping_sub(self.intro_started) < self.intro_hold_ms;
        if !held {
            for _ in 0..steps {
                self.director_step(source, wall)?;
            }
        }
        if self.framebuffer.dirty.is_empty() {
            Ok(0)
        } else {
            Ok(1)
        }
    }

    fn director_step(
        &mut self,
        source: &dyn AssetSource,
        wall: &dyn host::Clock,
    ) -> Result<(), Error> {
        self.steps = self.steps.wrapping_add(1);
        // Startup and playlist exhaustion both rebuild before this frame's
        // record work; a mid-step rebuild continues with the fresh record.
        if self.scheduler.current_record().is_none() {
            self.rebuild_show(source, wall)?;
        }
        self.ambient.tick(
            &mut self.render,
            &mut self.framebuffer,
            self.scheduler.rng_mut(),
            &mut self.master,
        )?;
        // Only steps that run the wipe animator draw the transition sprite;
        // a step that ends without refreshing it lets the sprite vanish.
        let mut animator_sprite = None;
        loop {
            let Some(index) = self.scheduler.current_record() else {
                self.rebuild_show(source, wall)?;
                continue;
            };
            let Some(record) = self.scheduler.recipe(index).copied() else {
                break;
            };
            if self.scheduler.special_record() == Some(index) {
                if self.sting_sound != 0 {
                    self.sounds.play(self.sting_sound);
                }
                self.scheduler.consume_special(index);
            }
            let bare = record.type_id == BARE_SCENE_CHANGE;
            if record.is_armed() {
                // The armed bit means "not running": while it is set the
                // record waits at its gate and only the transition animator
                // advances the scene/band toward the request.
                let satisfied = self.scheduler.request(record.gate_scene, record.gate_band);
                if !satisfied {
                    animator_sprite = self.scheduler.tick_wipe(&mut self.master);
                    break;
                }
                self.scheduler.set_running(index, true);
                if bare {
                    let wait = self
                        .scheduler
                        .rng_mut()
                        .next_below(COOLDOWN_RANGE)
                        .unwrap_or(0);
                    self.master.cooldown = COOLDOWN_MIN + wait;
                    self.scheduler.reset_wipe();
                    animator_sprite = self.scheduler.tick_wipe(&mut self.master);
                    break;
                }
                self.gag_activate(source, record);
            }
            if bare {
                animator_sprite = self.scheduler.tick_wipe(&mut self.master);
                if self.master.cooldown != 0 {
                    break;
                }
            } else {
                self.gag_tick(source);
                if self.gag_done(record) {
                    break;
                }
            }
            let (scene, band) = if record.type_id == BARE_SCENE_CHANGE {
                (record.commit_scene, record.commit_band)
            } else {
                // Gag completion draws committed fallbacks when the record
                // carries none.
                let mut scene = record.commit_scene;
                let mut band = record.commit_band;
                if scene == 0 {
                    scene = ((self.scheduler.rng_mut().next_u16() % 6) + 1) as u8;
                }
                if band == 0 {
                    band = (self.scheduler.rng_mut().next_u16() % 8) as i8;
                }
                (scene, band)
            };
            self.scheduler.commit(scene, band);
            self.scheduler.set_running(index, false);
            if self.scheduler.advance_cursor() {
                break;
            }
            self.ran_playlist = true;
            self.rebuild_show(source, wall)?;
        }
        if let Some(entry) = animator_sprite {
            self.draw_wipe(entry)?;
        }
        // The sprite overlay paints over the transition sprite, so it
        // must be drawn after the wipe draw.
        self.ambient.sprite_overlay_pass(&mut self.render, false)?;
        self.render
            .flush(&render::DEFAULT_FLUSH_ORDER, &mut self.framebuffer);
        Ok(())
    }

    /// Resolves the record's gag type, selects and arms its sequence, and
    /// sets the panorama origin.
    fn gag_activate(&mut self, source: &dyn AssetSource, record: Recipe) -> bool {
        // Every arm recomputes the origin from the scene origin; adjusting
        // the current value would carry a scroll shift into later gags.
        let indoor = self.ambient.modes.scene_mode == crate::ambient::SceneMode::Indoor;
        let (panorama_x, panorama_y) = if indoor {
            (0, 0)
        } else {
            let (scene_x, scene_y) = self.ambient.scene_origin;
            let base_x = scene_x.wrapping_add(1);
            let x = if record.flags & 0x400 != 0 {
                base_x.wrapping_add(0x110)
            } else {
                base_x
            };
            (x, scene_y)
        };
        self.ambient.panorama_origin = (panorama_x, panorama_y);
        let Some(handle) = self.gag_registry.resolve(record.type_id, source) else {
            return false;
        };
        let engine = self.gag_registry.engine_mut();
        if !engine.select(handle) {
            return false;
        }
        engine.arm(u16::from(record.sub_id));
        engine.set_panorama_origin(panorama_x as u16, panorama_y as u16);
        true
    }

    /// Runs one frame of the active gag script against the shared TTM
    /// state; returns whether anything drew.
    fn gag_tick(&mut self, source: &dyn AssetSource) -> bool {
        let Runtime {
            scheduler,
            gag_registry,
            render,
            framebuffer,
            cache,
            sounds,
            master,
            ..
        } = self;
        let frame_counter = master.frame_counter;
        let rng = scheduler.rng_mut();
        let mut host = DirectorHost {
            source,
            render,
            framebuffer,
            cache,
            sounds,
        };
        gag_registry
            .engine_mut()
            .tick(&mut host, rng, frame_counter)
    }

    /// True when a gag is active and its record's sequence has finished.
    fn gag_done(&self, record: Recipe) -> bool {
        if self.gag_registry.active_handle().is_none() {
            return false;
        }
        self.gag_registry
            .engine()
            .done(u16::from(record.sub_id))
    }

    /// Drops cached gag packs for the new playlist, rebuilds the schedule
    /// from the current date and time, folds each accepted record's flags
    /// into the scene modes, and rebuilds the ambient scene until it
    /// succeeds.
    fn rebuild_show(
        &mut self,
        source: &dyn AssetSource,
        wall: &dyn host::Clock,
    ) -> Result<(), Error> {
        let types: Vec<u8> = self
            .scheduler
            .playlist()
            .iter()
            .filter_map(|&index| self.scheduler.recipe(index))
            .map(|record| record.type_id)
            .filter(|&type_id| type_id != BARE_SCENE_CHANGE)
            .collect();
        for type_id in types {
            self.gag_registry.dispose_type(u16::from(type_id));
        }
        self.ambient.apply_gag_flags(MASK_ALL, MASK_ALL);
        let info = self.scheduler.rebuild(
            &mut self.settings,
            wall.time(),
            wall.date(),
            self.ran_playlist,
        )?;
        // The builder folds each accepted record's flags into the scene
        // modes; replay the same fold order so the layout and the per-tick
        // passes see the show's configuration from the start.
        for &(flags, state) in self.scheduler.folded_flags() {
            self.ambient.apply_gag_flags(flags, state);
        }
        self.ran_playlist = false;
        self.rebuilds = self.rebuilds.wrapping_add(1);
        loop {
            let outcome = self.ambient.scene_build(
                source,
                &self.settings,
                info.slot,
                info.holiday,
                self.scheduler.rng_mut(),
                &mut self.render,
                &mut self.framebuffer,
                &mut self.master,
            )?;
            if matches!(outcome, SceneBuildOutcome::Built(_)) {
                break;
            }
        }
        Ok(())
    }

    /// Draws the wipe row's curtain sprite: the row table's `obj_index`
    /// selects a frame of the shared wipe object table, positioned at the
    /// scene origin plus the entry offset. The sprite composites over the
    /// object layer with the detail pass run over the full frame rect.
    /// While the entry stays selected it is redrawn on every step that
    /// runs the transition animator: each draw publishes the freshly
    /// blitted region immediately
    /// and schedules a second publish one flush later, then restores the
    /// object layer from the background underlay — so the sprite stays
    /// continuously on screen while the animator runs and the restored
    /// underlay is published only one step after drawing stops, which is
    /// what makes it disappear once a gag body (or any other step that
    /// skips the animator) stops refreshing it.
    fn draw_wipe(&mut self, entry: WipeEntry) -> Result<(), Error> {
        #[cfg(test)]
        {
            self.wipe_draws = self.wipe_draws.wrapping_add(1);
        }
        let Some(objects) = self.wipe_objects.as_ref() else {
            return Ok(());
        };
        // Out-of-range indices draw nothing, so skipping on a bounds miss
        // matches the expected result.
        let Some(frame) = objects.frames.get(entry.obj_index as usize) else {
            return Ok(());
        };
        let origin = self.ambient.scene_origin;
        let x = origin.0 + i32::from(entry.dx);
        let y = origin.1 + i32::from(entry.dy);
        let flags = BlitFlags {
            mirror_x: entry.mirror,
            ..BlitFlags::default()
        };
        let rect = Rect::new(x, y, i32::from(frame.width), i32::from(frame.height));
        let _ = blit_raw(&mut self.render, BufferId::Shown, frame, x, y, flags);
        self.ambient
            .detail_at(&mut self.render, BufferId::Shown, rect, false);
        enqueue_present(&mut self.render, rect)?;
        self.render.enqueue(
            DrawOp {
                rect,
                source: BufferId::Shown,
                dest: BufferId::Compose,
                mode: MODE_PRESENT,
            },
            1,
        )?;
        enqueue_copy(
            &mut self.render,
            rect,
            BufferId::Background,
            BufferId::Shown,
        )
    }

    pub fn framebuffer(&self) -> &Framebuffer {
        &self.framebuffer
    }

    pub fn framebuffer_mut(&mut self) -> &mut Framebuffer {
        &mut self.framebuffer
    }

    pub fn render_mut(&mut self) -> &mut Render {
        &mut self.render
    }

    pub fn settings(&self) -> &Settings {
        &self.settings
    }

    pub fn settings_mut(&mut self) -> &mut Settings {
        &mut self.settings
    }

    pub fn sounds(&self) -> &SoundQueue {
        &self.sounds
    }

    pub fn sounds_mut(&mut self) -> &mut SoundQueue {
        &mut self.sounds
    }

    pub fn playlist(&self) -> &[usize] {
        self.scheduler.playlist()
    }

    pub fn record(&self, index: usize) -> Option<Recipe> {
        self.scheduler.recipe(index).copied()
    }

    pub fn cursor(&self) -> usize {
        self.scheduler.cursor()
    }

    pub fn scene(&self) -> u8 {
        self.scheduler.scene()
    }

    pub fn band(&self) -> u8 {
        self.scheduler.band()
    }

    pub fn base_scene(&self) -> u8 {
        self.scheduler.base_scene()
    }

    pub fn pending_band(&self) -> Option<i8> {
        self.scheduler.pending_band()
    }

    pub fn wipe_active(&self) -> bool {
        self.scheduler.active_sprite().is_some()
    }

    pub fn current_record(&self) -> Option<Recipe> {
        self.scheduler
            .current_record()
            .and_then(|index| self.scheduler.recipe(index))
            .copied()
    }

    pub fn record_running(&self) -> bool {
        self.current_record()
            .is_some_and(|record| !record.is_armed())
    }

    pub fn frame_counter(&self) -> u32 {
        self.master.frame_counter
    }

    pub fn cooldown(&self) -> u16 {
        self.master.cooldown
    }

    pub fn rebuild_count(&self) -> u32 {
        self.rebuilds
    }

    pub fn step_count(&self) -> u32 {
        self.steps
    }

    pub fn scene_modes(&self) -> &SceneModes {
        &self.ambient.modes
    }

    pub fn last_layout(&self) -> Option<&SceneLayout> {
        self.ambient.last_layout()
    }

    /// Names of the assets currently in use — the running gag's pack,
    /// sequences, objects, and the movie backdrop — for host display.
    pub fn resource_names(&self) -> Vec<String> {
        let mut out = Vec::new();
        self.write_resource_names(&mut out);
        let mut names = Vec::new();
        if out.is_empty() {
            return names;
        }
        for line in out.split(|&byte| byte == b'\n') {
            if let Ok(text) = core::str::from_utf8(line) {
                names.push(String::from(text));
            }
        }
        names
    }

    /// Writes the host name list into `out` as newline-separated names.
    pub fn write_resource_names(&self, out: &mut Vec<u8>) {
        let gag_running = self
            .current_record()
            .is_some_and(|record| !record.is_armed() && record.type_id != BARE_SCENE_CHANGE);
        if gag_running {
            if let Some(name) = self.gag_registry.active_name() {
                push_unique_name(out, name);
            }
            let engine = self.gag_registry.engine();
            for label in engine.active_sequence_labels() {
                push_unique_name(out, label);
            }
            if let Some(file) = engine.active_file() {
                push_unique_name(out, file);
            }
            for name in engine.active_object_names() {
                push_unique_name(out, name);
            }
        }
        if let Some(crate::ambient::Backdrop::Movie(name)) =
            self.ambient.last_layout().map(|layout| &layout.backdrop)
        {
            push_unique_name(out, name.as_bytes());
        }
    }
}

/// Appends a UTF-8 name unless it is empty or already present.
fn push_unique_name(out: &mut Vec<u8>, bytes: &[u8]) {
    if bytes.is_empty()
        || bytes.iter().any(|&byte| byte == b'\n')
        || core::str::from_utf8(bytes).is_err()
        || out.split(|&byte| byte == b'\n').any(|existing| existing == bytes)
    {
        return;
    }
    if !out.is_empty() {
        out.push(b'\n');
    }
    out.extend_from_slice(bytes);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ambient::Backdrop;
    use crate::corpus;
    use crate::host::{Date, Hm};
    use crate::schedule::time_seed;
    use crate::visual;
    use antics_assets::archive::Archive;

    struct TestSource<'a>(&'a Archive);

    impl AssetSource for TestSource<'_> {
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

    struct FixedWall {
        now: u32,
        date: Date,
        hm: Hm,
    }

    impl host::Clock for FixedWall {
        fn now_ms(&self) -> u32 {
            self.now
        }

        fn date(&self) -> Date {
            self.date
        }

        fn time(&self) -> Hm {
            self.hm
        }
    }

    fn load_archive() -> Archive {
        let map = corpus::read("RESOURCE.MAP");
        let data = corpus::read("RESOURCE.001");
        Archive::parse(&map, &data).unwrap()
    }

    fn shipped_settings() -> Settings {
        Settings {
            start_time: 900,
            num_days: 1,
            introduction: 1,
            current_year: 2021,
            current_month: 5,
            current_day: 10,
            ..Settings::default()
        }
    }

    fn boot() -> (Archive, FixedWall, Runtime) {
        boot_at(Hm::new(14, 45))
    }

    fn boot_at(hm: Hm) -> (Archive, FixedWall, Runtime) {
        let archive = load_archive();
        let wall = FixedWall {
            now: 1_000,
            date: Date::new(2026, 12, 20),
            hm,
        };
        let mut runtime = Runtime::new(shipped_settings()).unwrap();
        runtime.set_tables(antics_default_pack::tables());
        runtime.init(&TestSource(&archive), &wall).unwrap();
        runtime.intro_hold_ms = 0;
        // The first advance resyncs the actor clock without firing.
        runtime.tick(&TestSource(&archive), &wall).unwrap();
        assert_eq!(runtime.rebuild_count(), 0);
        assert_eq!(runtime.step_count(), 0);
        (archive, wall, runtime)
    }

    fn advance(runtime: &mut Runtime, source: &TestSource, wall: &mut FixedWall, delta: u32) {
        wall.now = wall.now.wrapping_add(delta);
        runtime.tick(source, wall).unwrap();
    }

    #[test]
    fn set_tables_applies_injected_sections_at_init() {
        let archive = load_archive();
        let mut wall = FixedWall {
            now: 1_000,
            date: Date::new(2026, 12, 20),
            hm: Hm::new(14, 45),
        };
        struct NoManifestSource<'a>(&'a Archive);
        impl AssetSource for NoManifestSource<'_> {
            fn load(&self, name: &str) -> Option<&[u8]> {
                if name.eq_ignore_ascii_case(antics_assets::VIN_RECORD) {
                    return None;
                }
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
        let manifest_free = NoManifestSource(&archive);
        let mut tables = antics_default_pack::tables();
        let mut movies = Vec::new();
        movies.push(5u8);
        for (role, name) in [
            (0u8, "NIGHT.SCR"),
            (1, "NIGHT.SCR"),
            (2, "NIGHT.SCR"),
            (3, "NIGHT.SCR"),
            (4, "INTRO.SCR"),
        ] {
            movies.push(role);
            movies.push(name.len() as u8);
            movies.extend_from_slice(name.as_bytes());
        }
        tables.set_section(antics_assets::tables::TAG_BACKGROUND_MOVIES, movies);

        let mut runtime = Runtime::new(shipped_settings()).unwrap();
        runtime.set_tables(tables);
        runtime.init(&manifest_free, &wall).unwrap();
        runtime.intro_hold_ms = 0;
        let source = TestSource(&archive);
        runtime.tick(&source, &wall).unwrap();
        advance(&mut runtime, &source, &mut wall, 50);
        let layout = runtime.last_layout().expect("scene laid out");
        assert_eq!(
            layout.backdrop,
            crate::ambient::Backdrop::Movie(String::from("NIGHT.SCR"))
        );
    }

    #[test]
    fn first_ticks_rebuild_the_pinned_show() {
        let (archive, mut wall, mut runtime) = boot();
        let source = TestSource(&archive);
        assert!(!runtime.framebuffer().dirty.is_empty());

        advance(&mut runtime, &source, &mut wall, 50);
        assert_eq!(runtime.rebuild_count(), 1);
        assert_eq!(runtime.step_count(), 2);
        assert_eq!(runtime.frame_counter(), 4);
        assert_eq!(
            runtime.playlist(),
            &[30, 3, 17, 77, 54, 54, 54, 54, 54, 74, 28, 51, 5, 6, 34, 65, 24]
        );
        // The first record is a gag; the transition animator does not run
        // while a gag body executes, so the seeded band stays put.
        assert_eq!((runtime.scene(), runtime.band()), (4, 2));
        assert_eq!(runtime.cursor(), 0);
        assert!(runtime.record_running());
        assert_eq!(runtime.cooldown(), 0);
        assert!(runtime.framebuffer().dirty.len() >= 1);
    }

    #[test]
    fn startup_image_holds_before_the_first_rebuild() {
        let (archive, mut wall, mut runtime) = boot();
        let source = TestSource(&archive);
        runtime.intro_hold_ms = INTRO_HOLD_MS;

        for _ in 0..40 {
            advance(&mut runtime, &source, &mut wall, 50);
        }
        assert_eq!(runtime.step_count(), 0, "held steps are discarded");
        assert_eq!(runtime.rebuild_count(), 0);

        advance(&mut runtime, &source, &mut wall, 1_050);
        assert_eq!(runtime.rebuild_count(), 1, "show starts after the hold");
        assert!(runtime.step_count() > 0);
    }

    #[test]
    fn master_and_director_cadence_follow_the_timer_slots() {
        let (archive, mut wall, mut runtime) = boot();
        let source = TestSource(&archive);

        advance(&mut runtime, &source, &mut wall, 50);
        assert_eq!((runtime.frame_counter(), runtime.step_count()), (4, 2));

        advance(&mut runtime, &source, &mut wall, 16);
        assert_eq!((runtime.frame_counter(), runtime.step_count()), (5, 2));

        advance(&mut runtime, &source, &mut wall, 34);
        assert_eq!((runtime.frame_counter(), runtime.step_count()), (7, 3));
        assert_eq!(runtime.rebuild_count(), 1);
    }

    #[test]
    fn records_complete_in_order_and_commit_their_follow_ups() {
        let (archive, mut wall, mut runtime) = boot();
        let source = TestSource(&archive);
        advance(&mut runtime, &source, &mut wall, 50);
        assert!(runtime.record_running());

        let playlist = runtime.playlist().to_vec();
        let mut prev_cursor = runtime.cursor();
        let mut completed = 0;
        let mut ticks = 0;
        while runtime.cursor() < 5 && ticks < 5_000 {
            let index = playlist[prev_cursor];
            let record = runtime.record(index).unwrap();
            advance(&mut runtime, &source, &mut wall, 50);
            ticks += 1;
            if runtime.cursor() == prev_cursor {
                continue;
            }
            assert!(
                runtime.record(index).unwrap().is_armed(),
                "record {index} re-arms on completion"
            );
            if record.type_id == BARE_SCENE_CHANGE {
                assert_eq!(runtime.scene(), record.commit_scene);
                assert_eq!(runtime.band(), record.commit_band.clamp(0, 7) as u8);
            } else {
                assert!((1..=6).contains(&runtime.scene()), "gag scene fallback");
                assert!(runtime.band() <= 7, "gag band fallback");
            }
            prev_cursor = runtime.cursor();
            completed += 1;
        }
        assert_eq!(runtime.cursor(), 5);
        assert_eq!(completed, 5);
    }

    #[test]
    fn playlist_exhaustion_rebuilds_the_show() {
        let (archive, mut wall, mut runtime) = boot();
        let source = TestSource(&archive);
        advance(&mut runtime, &source, &mut wall, 50);

        let mut ticks = 0;
        while runtime.rebuild_count() == 1 && ticks < 6_000 {
            advance(&mut runtime, &source, &mut wall, 100);
            ticks += 1;
        }
        assert_eq!(
            runtime.rebuild_count(),
            2,
            "show rebuilds after playlist exhaustion ({ticks} ticks)"
        );
        assert!(!runtime.playlist().is_empty());
        assert_eq!(runtime.cursor(), 0);
    }

    #[test]
    fn record_flags_fold_into_the_scene_modes_during_the_build() {
        let (archive, mut wall, mut runtime) = boot();
        let source = TestSource(&archive);
        advance(&mut runtime, &source, &mut wall, 50);

        // The builder folds each accepted record's flags and state into the
        // scene modes before the layout: the playlist's record 3 carries
        // flag 0x0200 (layout variant 0) and record 77 state 0x10.
        assert_eq!(runtime.scene_modes().layout_variant, Some(0));
        assert_eq!(runtime.scene_modes().placement_mask, 2);

        let playlist = runtime.playlist().to_vec();
        let target = 3;
        let target_record = runtime.record(playlist[target]).unwrap();
        assert_ne!(target_record.type_id, BARE_SCENE_CHANGE);

        let mut ticks = 0;
        while !(runtime.cursor() == target && runtime.record_running()) && ticks < 4_000 {
            advance(&mut runtime, &source, &mut wall, 50);
            ticks += 1;
        }
        assert_eq!(runtime.cursor(), target);
        assert!(runtime.record_running());
        // Activation leaves the folded modes alone.
        assert_eq!(runtime.scene_modes().layout_variant, Some(0));
        assert_eq!(runtime.scene_modes().placement_mask, 2);
        assert_eq!(runtime.cooldown(), 0);
    }

    #[test]
    fn gag_arms_recompute_the_panorama_origin_each_time() {
        let (archive, mut wall, mut runtime) = boot();
        let source = TestSource(&archive);
        advance(&mut runtime, &source, &mut wall, 50);

        let recipe = runtime.record(runtime.playlist()[0]).unwrap();
        assert_ne!(recipe.type_id, BARE_SCENE_CHANGE);
        let base = (
            runtime.ambient.scene_origin.0.wrapping_add(1),
            runtime.ambient.scene_origin.1,
        );

        let mut plain = recipe;
        plain.flags &= !0x400;
        let mut scroll = recipe;
        scroll.flags |= 0x400;

        assert!(runtime.gag_activate(&source, plain));
        assert_eq!(runtime.ambient.panorama_origin, base);

        assert!(runtime.gag_activate(&source, scroll));
        assert_eq!(
            runtime.ambient.panorama_origin,
            (base.0.wrapping_add(0x110), base.1)
        );

        assert!(runtime.gag_activate(&source, plain));
        assert_eq!(
            runtime.ambient.panorama_origin, base,
            "an unflagged arm after a flagged one returns to the base origin"
        );

        assert!(runtime.gag_activate(&source, scroll));
        assert!(runtime.gag_activate(&source, scroll));
        assert_eq!(
            runtime.ambient.panorama_origin,
            (base.0.wrapping_add(0x110), base.1),
            "flagged arms do not accumulate the scroll shift"
        );

        runtime.ambient.modes.scene_mode = crate::ambient::SceneMode::Indoor;
        assert!(runtime.gag_activate(&source, scroll));
        assert_eq!(runtime.ambient.panorama_origin, (0, 0));
    }

    fn dump(runtime: &Runtime, name: &str) {
        let framebuffer = runtime.framebuffer();
        let image = visual::Image {
            width: u32::from(framebuffer.width),
            height: u32::from(framebuffer.height),
            pixels: &framebuffer.pixels,
            palette: &framebuffer.palette,
        };
        let encoded = visual::encode_bmp(&image).unwrap();
        let path = visual::write_bmp("m3", name, &image).unwrap();
        assert_eq!(visual::read(&path).unwrap(), encoded);
        visual::write_ppm("m3", name, &image).unwrap();
    }

    #[test]
    fn curtain_sprites_draw_into_the_framebuffer() {
        let (archive, mut wall, mut runtime) = boot();
        let source = TestSource(&archive);
        advance(&mut runtime, &source, &mut wall, 50);

        let objects = runtime.wipe_objects.as_ref().expect("wipe table loaded");
        assert!(
            objects.frames.len() > 32,
            "the wipe object table covers every shipped obj_index"
        );
        let index = objects
            .frames
            .iter()
            .position(|frame| frame.pixels.iter().any(|&pixel| pixel != 0))
            .expect("some visible frame");
        let frame = &objects.frames[index];
        let (frame_width, frame_height) = (i32::from(frame.width), i32::from(frame.height));
        // Anchor the entry at a fixed on-canvas point regardless of origin.
        let origin = runtime.ambient.scene_origin;
        let entry = WipeEntry {
            obj_index: index as u16,
            mirror: false,
            dx: (320 - origin.0) as i16,
            dy: (240 - origin.1) as i16,
        };

        let framebuffer = runtime.framebuffer_mut();
        framebuffer.dirty_clear();
        framebuffer.pixels.fill(0);
        let before = framebuffer.pixels.clone();

        runtime.draw_wipe(entry).unwrap();
        let Runtime {
            render,
            framebuffer,
            ..
        } = &mut runtime;
        render.flush(&render::DEFAULT_FLUSH_ORDER, framebuffer);
        assert_ne!(
            framebuffer.pixels, before,
            "curtain sprite changed the framebuffer"
        );
        assert!(
            !framebuffer.dirty.is_empty(),
            "curtain sprite marked dirty rects"
        );

        // Queued ops clip to 8-pixel byte columns; mirror that for the
        // region checks below.
        let cols_start = ((320i32 >> 3) << 3) as usize;
        let cols_width = (((320 & 7) + frame_width + 7) >> 3) << 3;
        let cols_end = (cols_start as i32 + cols_width).min(640) as usize;
        let rows = 240usize..(240 + frame_height).min(480) as usize;
        {
            let shown = render.buffers.get(BufferId::Shown);
            let background = render.buffers.get(BufferId::Background);
            for row in rows.clone() {
                let start = row * 640;
                assert_eq!(
                    &shown[start + cols_start..start + cols_end],
                    &background[start + cols_start..start + cols_end],
                    "object layer restored from the underlay (row {row})"
                );
            }
        }

        // The delayed present publishes the restored region one flush later.
        render.flush(&render::DEFAULT_FLUSH_ORDER, framebuffer);
        let background = render.buffers.get(BufferId::Background);
        for row in rows {
            let start = row * 640;
            assert_eq!(
                &framebuffer.pixels[start + cols_start..start + cols_end],
                &background[start + cols_start..start + cols_end],
                "restored region published on the next flush (row {row})"
            );
        }
    }

    fn movie_backdrop(runtime: &Runtime) -> String {
        match &runtime.last_layout().expect("scene laid out").backdrop {
            Backdrop::Movie(name) => name.clone(),
            Backdrop::Solid => panic!("expected a movie backdrop"),
        }
    }

    #[test]
    fn resource_names_include_running_gag_and_movie_backdrop() {
        let (archive, mut wall, mut runtime) = boot();
        let source = TestSource(&archive);
        advance(&mut runtime, &source, &mut wall, 50);

        let names = runtime.resource_names();
        let backdrop = movie_backdrop(&runtime);
        assert!(names.iter().any(|name| name == &backdrop));
        let gag = runtime
            .gag_registry
            .active_name()
            .expect("running gag has an active registry entry");
        let gag = String::from_utf8_lossy(gag).into_owned();
        assert!(names.iter().any(|name| name == &gag));
        assert!(names.iter().all(|name| !name.is_empty()));
        let mut unique = names.clone();
        unique.sort();
        unique.dedup();
        assert_eq!(unique.len(), names.len(), "resource names are unique");
    }

    #[test]
    fn resource_names_omit_gag_details_on_a_bare_scene_change() {
        let (archive, mut wall, mut runtime) = boot();
        let source = TestSource(&archive);
        advance(&mut runtime, &source, &mut wall, 50);

        let playlist = runtime.playlist().to_vec();
        let target = playlist
            .iter()
            .enumerate()
            .skip(1)
            .find_map(|(index, &recipe)| {
                runtime
                    .record(recipe)
                    .filter(|record| record.type_id == BARE_SCENE_CHANGE)
                    .map(|_| index)
            })
            .expect("playlist has a bare scene change");
        let mut ticks = 0;
        while !(runtime.cursor() == target && runtime.record_running()) && ticks < 8_000 {
            advance(&mut runtime, &source, &mut wall, 50);
            ticks += 1;
        }
        assert_eq!(runtime.cursor(), target);
        assert!(runtime.record_running());

        let gag = runtime
            .gag_registry
            .active_name()
            .expect("previous gag entry stays registered")
            .to_vec();
        let gag = String::from_utf8_lossy(&gag).into_owned();
        let names = runtime.resource_names();
        assert!(!names.iter().any(|name| name == &gag));
        let backdrop = movie_backdrop(&runtime);
        assert!(names.iter().any(|name| name == &backdrop));
    }

    #[test]
    fn push_unique_name_skips_duplicates_and_empties() {
        let mut names = Vec::new();
        push_unique_name(&mut names, b"ALPHA");
        push_unique_name(&mut names, b"");
        push_unique_name(&mut names, b"\xff");
        push_unique_name(&mut names, b"BETA");
        push_unique_name(&mut names, b"ALPHA");
        assert_eq!(names.as_slice(), b"ALPHA\nBETA");
    }

    #[test]
    fn m3_intro_background_dumps_after_startup() {
        let (archive, _wall, runtime) = boot();
        let intro = resource::load_scene(&TestSource(&archive), "INTRO.SCR").unwrap();
        assert_eq!((intro.width, intro.height), (640, 480));
        assert!(!runtime.framebuffer().dirty.is_empty());
        assert_eq!(runtime.framebuffer().pixels, intro.pixels);
        dump(&runtime, "intro");
    }

    #[test]
    fn m3_scene_build_dumps_day_and_night() {
        let (archive, mut wall, mut runtime) = boot();
        let source = TestSource(&archive);
        advance(&mut runtime, &source, &mut wall, 50);
        assert_eq!(runtime.rebuild_count(), 1);
        let layout = runtime.last_layout().expect("scene laid out");
        assert!(
            matches!(&layout.backdrop, Backdrop::Movie(name) if name.starts_with("OCEAN")),
            "daytime backdrop: {:?}",
            layout.backdrop
        );
        dump(&runtime, "scene-day");

        // The evening half-hour slot (>= 12) always takes NIGHT.SCR.
        let night_hm = (0..24u8)
            .flat_map(|hour| [0, 30].map(move |minute| Hm::new(hour, minute)))
            .find(|hm| time_seed(*hm, 900) >= 12)
            .expect("some half-hour lands in an evening slot");
        let (archive, mut wall, mut runtime) = boot_at(night_hm);
        let source = TestSource(&archive);
        advance(&mut runtime, &source, &mut wall, 50);
        let layout = runtime.last_layout().expect("scene laid out");
        assert_eq!(layout.backdrop, Backdrop::Movie(String::from("NIGHT.SCR")));
        dump(&runtime, "scene-night");
    }

    #[test]
    fn m3_mid_wipe_transition_dumps() {
        let (archive, mut wall, mut runtime) = boot();
        let source = TestSource(&archive);
        advance(&mut runtime, &source, &mut wall, 50);

        let mut ticks = 0;
        while !(runtime.scene() != runtime.base_scene() && runtime.wipe_active()) && ticks < 4_000 {
            advance(&mut runtime, &source, &mut wall, 50);
            ticks += 1;
        }
        assert!(
            runtime.scene() != runtime.base_scene() && runtime.wipe_active(),
            "reached a live transition after {ticks} ticks"
        );
        dump(&runtime, "mid-wipe");
    }

    /// Compares the selected wipe sprite's rect between the presented
    /// framebuffer and the background underlay: a difference means the
    /// sprite is on screen, full equality means the delayed restore
    /// published and it vanished.
    fn wipe_sprite_on_screen(runtime: &Runtime) -> Option<bool> {
        let entry = runtime.scheduler.active_sprite()?;
        let frame = runtime
            .wipe_objects
            .as_ref()?
            .frames
            .get(entry.obj_index as usize)?;
        let (origin_x, origin_y) = runtime.ambient.scene_origin;
        let x = (origin_x + i32::from(entry.dx)).max(0);
        let y = (origin_y + i32::from(entry.dy)).max(0);
        let cols_start = ((x >> 3) << 3) as usize;
        let cols_width = (((x & 7) + i32::from(frame.width) + 7) >> 3) << 3;
        let cols_end = (cols_start as i32 + cols_width).min(640) as usize;
        let rows = y as usize..(y + i32::from(frame.height)).min(480) as usize;
        let background = runtime.render.buffers.get(BufferId::Background);
        let mut differs = false;
        for row in rows {
            let start = row * 640;
            for col in cols_start..cols_end {
                if runtime.framebuffer.pixels[start + col] != background[start + col] {
                    differs = true;
                }
            }
        }
        Some(differs)
    }

    #[test]
    fn gag_body_stops_refreshing_the_transition_sprite() {
        let (archive, mut wall, mut runtime) = boot();
        let source = TestSource(&archive);

        // Mid-transition the animator path runs every step, so the last
        // selected entry is drawn and published on screen.
        let mut ticks = 0;
        loop {
            assert!(ticks < 8_000, "reached a gate-wait transition");
            ticks += 1;
            let draws_before = runtime.wipe_draws;
            advance(&mut runtime, &source, &mut wall, 50);
            let waiting = !runtime.record_running() && runtime.wipe_active();
            if waiting {
                assert!(
                    runtime.wipe_draws > draws_before,
                    "sprite drawn while the animator runs"
                );
                let visible = wipe_sprite_on_screen(&runtime).expect("selected entry has a frame");
                assert!(visible, "sprite visible while the animator runs");
                break;
            }
        }

        // Once a gag body (whose steps skip the animator call) owns the
        // record, the draw path stops refreshing the frozen pose.
        let mut gag_ticks = 0;
        let mut draws_at_gag_start = None;
        loop {
            assert!(ticks < 16_000, "reached a running gag with a stale entry");
            ticks += 1;
            advance(&mut runtime, &source, &mut wall, 50);
            let gag_running = runtime.record_running()
                && runtime
                    .current_record()
                    .is_some_and(|record| record.type_id != BARE_SCENE_CHANGE)
                && runtime.wipe_active();
            if gag_running {
                gag_ticks += 1;
                draws_at_gag_start.get_or_insert(runtime.wipe_draws);
                if gag_ticks == 3 {
                    break;
                }
            }
        }
        assert_eq!(
            runtime.wipe_draws,
            draws_at_gag_start.unwrap(),
            "gag body steps never redraw the wipe sprite"
        );
    }

    #[test]
    fn transition_sprite_delayed_restore_publishes_underlay() {
        let (archive, mut wall, mut runtime) = boot();
        let source = TestSource(&archive);
        advance(&mut runtime, &source, &mut wall, 50);
        let entry = WipeEntry {
            obj_index: 0,
            mirror: true,
            dx: 465,
            dy: 217,
        };
        let background = runtime.render.buffers.get(BufferId::Background).to_vec();
        let shown_before = runtime.render.buffers.get(BufferId::Shown).to_vec();
        runtime.draw_wipe(entry).unwrap();
        assert_ne!(
            runtime.render.buffers.get(BufferId::Shown),
            shown_before.as_slice(),
            "the wipe sprite is blitted before the restore"
        );
        runtime
            .render
            .flush(&render::DEFAULT_FLUSH_ORDER, &mut runtime.framebuffer);
        assert_eq!(
            runtime.render.buffers.get(BufferId::Shown),
            background.as_slice(),
            "the delayed copy restores the underlay one flush later"
        );
        runtime
            .render
            .flush(&render::DEFAULT_FLUSH_ORDER, &mut runtime.framebuffer);
        let frame = runtime.wipe_objects.as_ref().unwrap().frames[0].clone();
        let (origin_x, origin_y) = runtime.ambient.scene_origin;
        let x = (origin_x + i32::from(entry.dx)).max(0) as usize;
        let y = (origin_y + i32::from(entry.dy)).max(0) as usize;
        let width = usize::from(frame.width);
        let height = usize::from(frame.height);
        for row in y..(y + height).min(480) {
            for col in x..(x + width).min(640) {
                assert_eq!(
                    runtime.framebuffer.pixels[row * 640 + col],
                    background[row * 640 + col],
                    "the second present publishes the restored underlay at ({col},{row})"
                );
            }
        }
    }

    #[test]
    fn m4_running_gag_dumps_animated_gag_frames() {
        let (archive, mut wall, mut runtime) = boot();
        let source = TestSource(&archive);
        advance(&mut runtime, &source, &mut wall, 50);
        assert!(runtime.record_running());
        for _ in 0..10 {
            advance(&mut runtime, &source, &mut wall, 50);
        }
        let active = runtime
            .gag_registry
            .engine()
            .sprites()
            .iter()
            .filter(|sprite| sprite.node.play_state != 0)
            .count();
        assert!(active > 0, "running gag has active sprites");
        let first = runtime.framebuffer().pixels.clone();
        let image = visual::Image {
            width: u32::from(runtime.framebuffer().width),
            height: u32::from(runtime.framebuffer().height),
            pixels: &runtime.framebuffer().pixels,
            palette: &runtime.framebuffer().palette,
        };
        let path = visual::write_bmp("m4", "gag-jog-a", &image).unwrap();
        assert_eq!(visual::read(&path).unwrap(), visual::encode_bmp(&image).unwrap());
        visual::write_ppm("m4", "gag-jog-a", &image).unwrap();

        for _ in 0..120 {
            advance(&mut runtime, &source, &mut wall, 50);
        }
        let second = runtime.framebuffer().pixels.clone();
        assert_ne!(first, second, "gag animation changes the framebuffer");
        let image = visual::Image {
            width: u32::from(runtime.framebuffer().width),
            height: u32::from(runtime.framebuffer().height),
            pixels: &runtime.framebuffer().pixels,
            palette: &runtime.framebuffer().palette,
        };
        visual::write_bmp("m4", "gag-jog-b", &image).unwrap();
        visual::write_ppm("m4", "gag-jog-b", &image).unwrap();
    }

    /// Steps a running gag frame-by-frame and checks the default blit's
    /// erase protocol: a pixel the framebuffer gained two advances ago must
    /// either be re-published as current content by now or read as
    /// background — a sprite's vacated rect may not linger as a stale frame.
    #[test]
    fn running_gag_leaves_no_previous_frames_in_the_framebuffer() {
        let (archive, mut wall, mut runtime) = boot();
        let source = TestSource(&archive);
        advance(&mut runtime, &source, &mut wall, 50);
        assert!(runtime.record_running());
        for _ in 0..10 {
            advance(&mut runtime, &source, &mut wall, 50);
        }
        let mut prev = runtime.framebuffer().pixels.clone();
        let mut prev2 = prev.clone();
        let mut stale = vec![false; prev.len()];
        let mut animated = false;
        for _ in 0..40 {
            runtime.framebuffer_mut().dirty_clear();
            advance(&mut runtime, &source, &mut wall, 50);
            let dirty = runtime.framebuffer().dirty.clone();
            let fb = &runtime.framebuffer().pixels;
            let background = runtime.render.buffers.get(BufferId::Background);
            let mut flagged = vec![false; fb.len()];
            for index in 0..fb.len() {
                let x = (index % 640) as i32;
                let y = (index / 640) as i32;
                let republished = dirty.iter().any(|rect| {
                    x >= rect.x && x < rect.right() && y >= rect.y && y < rect.bottom()
                });
                if stale[index] {
                    assert!(
                        republished || fb[index] == background[index],
                        "pixel ({x},{y}) still shows a frame the gag drew earlier"
                    );
                }
                if prev[index] != prev2[index] {
                    animated = true;
                    if !republished && fb[index] != background[index] {
                        flagged[index] = true;
                    }
                }
            }
            stale = flagged;
            prev2 = prev;
            prev = fb.clone();
        }
        assert!(animated, "the gag animates while observed");
    }

    #[test]
    fn sting_falls_back_to_the_top_slot_and_honours_overrides() {
        let archive = load_archive();
        let wall = FixedWall {
            now: 1_000,
            date: Date::new(2026, 12, 20),
            hm: Hm::new(14, 45),
        };
        let source = TestSource(&archive);
        let mut runtime = Runtime::new(shipped_settings()).unwrap();
        runtime.set_tables(antics_default_pack::tables());
        runtime.init(&source, &wall).unwrap();
        assert_eq!(runtime.sting_sound, STING_SOUND_ID);

        let mut runtime = Runtime::new(shipped_settings()).unwrap();
        let mut tables = antics_default_pack::tables();
        let mut section = Vec::new();
        section.push(0u8);
        tables.set_section(antics_assets::tables::TAG_STING_SOUND, section);
        runtime.set_tables(tables);
        runtime.init(&source, &wall).unwrap();
        assert_eq!(runtime.sting_sound, 0, "an explicit 0 disables the sting");
    }

    #[test]
    fn init_rejects_recipes_whose_gag_types_are_missing_from_the_registry() {
        let archive = load_archive();
        let wall = FixedWall {
            now: 1_000,
            date: Date::new(2026, 12, 20),
            hm: Hm::new(14, 45),
        };
        let source = TestSource(&archive);
        let mut runtime = Runtime::new(shipped_settings()).unwrap();
        let mut tables = antics_default_pack::tables();
        let mut section = 1u16.to_le_bytes().to_vec();
        section.extend_from_slice(&0x0065u16.to_le_bytes());
        section.extend_from_slice(b"ACTIVITY.ADS");
        section.extend_from_slice(&[0; 1]);
        tables.set_section(antics_assets::tables::TAG_ADS_REGISTRY, section);
        runtime.set_tables(tables);
        assert_eq!(runtime.init(&source, &wall), Err(Error::InvalidTables));
    }

    #[test]
    fn sound_events_are_gated_by_enabled_and_loaded_waves() {
        let archive = load_archive();
        let wall = FixedWall {
            now: 1_000,
            date: Date::new(2026, 12, 20),
            hm: Hm::new(14, 45),
        };
        struct WaveSource<'a>(&'a Archive);
        impl AssetSource for WaveSource<'_> {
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
            fn wave(&self, id: u8) -> Option<&[u8]> {
                if id == 1 {
                    Some(&[])
                } else {
                    None
                }
            }
        }
        let source = WaveSource(&archive);
        let settings = Settings {
            sounds: true,
            ..shipped_settings()
        };
        let mut runtime = Runtime::new(settings).unwrap();
        runtime.set_tables(antics_default_pack::tables());
        runtime.init(&source, &wall).unwrap();
        assert!(runtime.sounds().is_loaded(1));
        assert!(!runtime.sounds().is_loaded(2));
        assert_eq!(runtime.sounds().pending(), 0);

        let mut host = DirectorHost {
            source: &source,
            render: &mut runtime.render,
            framebuffer: &mut runtime.framebuffer,
            cache: &mut runtime.cache,
            sounds: &mut runtime.sounds,
        };
        host.play_sound(1);
        host.play_sound(2);
        host.play_sound(26);
        assert_eq!(runtime.sounds().pending(), 1);
        assert_eq!(runtime.sounds_mut().pop(), Some(1));
        runtime.sounds_mut().set_enabled(false);
        host = DirectorHost {
            source: &source,
            render: &mut runtime.render,
            framebuffer: &mut runtime.framebuffer,
            cache: &mut runtime.cache,
            sounds: &mut runtime.sounds,
        };
        host.play_sound(1);
        assert_eq!(runtime.sounds().pending(), 0);
    }

    #[test]
    fn moving_object_leaves_no_trail_after_capture_restore() {
        let archive = load_archive();
        let wall = FixedWall {
            now: 1_000,
            date: Date::new(2026, 12, 20),
            hm: Hm::new(14, 45),
        };
        let source = TestSource(&archive);
        let mut runtime = Runtime::new(shipped_settings()).unwrap();
        runtime.set_tables(antics_default_pack::tables());
        runtime.init(&source, &wall).unwrap();

        let rect_a = Rect::new(120, 120, 8, 8);
        let rect_b = Rect::new(160, 120, 8, 8);
        let union = Rect::new(120, 120, 48, 8);

        // Capture before drawing, mirroring the a054-before-a064 page order.
        let captured = {
            let mut host = DirectorHost {
                source: &source,
                render: &mut runtime.render,
                framebuffer: &mut runtime.framebuffer,
                cache: &mut runtime.cache,
                sounds: &mut runtime.sounds,
            };
            let captured = host.capture_region(union).expect("union rect is on-canvas");
            host.draw_rect(rect_a, 2, true, 2);
            captured
        };
        let Runtime {
            render,
            framebuffer,
            ..
        } = &mut runtime;
        render.flush(&render::DEFAULT_FLUSH_ORDER, framebuffer);

        {
            let mut host = DirectorHost {
                source: &source,
                render: &mut runtime.render,
                framebuffer: &mut runtime.framebuffer,
                cache: &mut runtime.cache,
                sounds: &mut runtime.sounds,
            };
            host.restore_region(union, &captured);
            host.present_rect(union);
            host.draw_rect(rect_b, 5, true, 5);
        }
        let Runtime {
            render,
            framebuffer,
            ..
        } = &mut runtime;
        render.flush(&render::DEFAULT_FLUSH_ORDER, framebuffer);

        let fb_width = runtime.framebuffer.width as usize;
        for y in rect_a.y..rect_a.bottom() {
            for x in rect_a.x..rect_a.right() {
                let offset = (y - union.y) as usize * union.w as usize + (x - union.x) as usize;
                assert_eq!(
                    runtime.framebuffer.pixels[y as usize * fb_width + x as usize],
                    captured[offset],
                    "pixel ({x},{y}) keeps its background after the move"
                );
            }
        }
        for y in rect_b.y..rect_b.bottom() {
            for x in rect_b.x..rect_b.right() {
                assert_eq!(
                    runtime.framebuffer.pixels[y as usize * fb_width + x as usize],
                    5,
                    "pixel ({x},{y}) shows the new frame"
                );
            }
        }
    }

    #[test]
    fn filled_ellipse_covers_full_rows_not_just_the_center_column() {
        for radius in [1, 3, 8, 16] {
            let points = ellipse_points(0, 0, radius, true);
            let set: std::collections::BTreeSet<(i32, i32)> = points.iter().copied().collect();
            let mut columns = std::collections::BTreeSet::new();
            for dy in -radius..=radius {
                let dx = (radius * radius - dy * dy).isqrt();
                let row: Vec<i32> = points
                    .iter()
                    .filter(|&&(_, y)| y == dy)
                    .map(|&(x, _)| x)
                    .collect();
                let expected: Vec<i32> = (-dx..=dx).collect();
                assert_eq!(row, expected, "radius {radius}, row {dy}");
                columns.extend(expected);
            }
            assert!(
                columns.len() > 1,
                "radius {radius}: more than the center column exists"
            );
            let center_row: Vec<i32> = points
                .iter()
                .filter(|&&(_, y)| y == 0)
                .map(|&(x, _)| x)
                .collect();
            assert_eq!(
                center_row,
                (-radius..=radius).collect::<Vec<i32>>(),
                "radius {radius}: the widest row spans the full diameter"
            );
            for &(x, y) in &points {
                assert!(set.contains(&(-x, y)) && set.contains(&(x, -y)));
            }
            let ideal = core::f64::consts::PI * (radius * radius) as f64;
            let count = points.len() as f64;
            assert!(
                (count - ideal).abs() <= 10.0 * radius as f64 + 10.0,
                "radius {radius}: {count} pixels vs ideal disk area {ideal}"
            );
        }
    }

    #[test]
    fn filled_ellipse_translates_with_its_center() {
        for radius in [1, 8] {
            let origin = ellipse_points(0, 0, radius, true);
            let shifted: Vec<(i32, i32)> = ellipse_points(100, -20, radius, true)
                .iter()
                .map(|&(x, y)| (x - 100, y + 20))
                .collect();
            assert_eq!(shifted, origin, "radius {radius}");
        }
    }

    #[test]
    fn unfilled_ellipse_outline_forms_a_closed_ring() {
        for radius in [1, 3, 8, 16] {
            let points = ellipse_points(0, 0, radius, false);
            assert!(!points.is_empty());
            let set: std::collections::BTreeSet<(i32, i32)> = points.iter().copied().collect();
            assert!(set.contains(&(radius, 0)) && set.contains(&(-radius, 0)));
            assert!(set.contains(&(0, radius)) && set.contains(&(0, -radius)));
            for offset in -radius..=radius {
                assert!(
                    set.iter().any(|&(_, y)| y == offset),
                    "radius {radius}: row {offset} covered"
                );
                assert!(
                    set.iter().any(|&(x, _)| x == offset),
                    "radius {radius}: column {offset} covered"
                );
            }
            for &(x, y) in &points {
                let distance = x * x + y * y;
                assert!(distance <= radius * radius, "point ({x},{y}) outside");
                assert!(
                    distance > radius * radius - 2 * radius - 1,
                    "point ({x},{y}) strays from the boundary"
                );
            }
        }
    }

    #[test]
    fn degenerate_ellipse_radii_draw_a_single_center_pixel() {
        assert_eq!(ellipse_points(7, -3, 0, true), [(7, -3)]);
        let outline = ellipse_points(7, -3, 0, false);
        assert!(!outline.is_empty());
        assert!(outline.iter().all(|&point| point == (7, -3)));
        assert!(ellipse_points(0, 0, -1, true).is_empty());
        assert!(ellipse_points(0, 0, -1, false).is_empty());
    }
}
