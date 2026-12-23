use alloc::string::String;

use antics_assets::bmp::{BitmapSet, Frame};

use crate::dirty::Rect;
use crate::error::Error;
use crate::host::AssetSource;
use crate::render::{
    blit_sprite, BlitFlags, BufferId, Clip, DrawOp, Render, SourceImage, MODE_PRESENT,
};
use crate::settings::Settings;
use crate::tables::{Tables, TAG_BACKGROUND_MOVIES, TAG_HOLIDAY_RECTS, TAG_WAVE_FRAME_TRACKS};
use crate::time::Master;
pub const SHARED_BITMAP_NAME: &str = "BACKGRND.BMP";
pub const FOAM_BITMAP_NAME: &str = "MRAFT.BMP";
pub const HOLIDAY_BITMAP_NAME: &str = "HOLIDAY.BMP";

pub const WAVE_SLOTS: usize = 30;
pub const DRIFTER_SLOTS: usize = 15;
pub const WAVE_BUDGETS: [u8; 4] = [30, 4, 2, 1];
pub const DRIFTER_BUDGETS: [u8; 3] = [8, 4, 2];
pub const WAVE_ACTIVITY_THRESHOLD: u16 = 100;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BackgroundMovies {
    pub day: [String; 3],
    pub night: String,
    pub intro: String,
}

#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub struct HolidayAnchor {
    pub sprite: u16,
    pub dx: i32,
    pub dy: i32,
    pub w: i32,
    pub h: i32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HolidayAnchors {
    pub entries: [HolidayAnchor; 4],
}

impl HolidayAnchors {
    pub fn for_id(&self, holiday_id: u8) -> Option<&HolidayAnchor> {
        if (1..=4).contains(&holiday_id) {
            self.entries.get((holiday_id - 1) as usize)
        } else {
            None
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WaveFrameTracks {
    pub rows: [[i8; 8]; 3],
}

impl WaveFrameTracks {
    pub fn for_type(&self, kind: u8) -> Option<&[i8; 8]> {
        let index = match kind {
            1 => 2,
            2 => 1,
            3 => 0,
            _ => return None,
        };
        self.rows.get(index)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AmbientTables {
    pub background: BackgroundMovies,
    pub holiday: HolidayAnchors,
    pub wave_tracks: WaveFrameTracks,
}

fn read_u16(data: &[u8], offset: usize) -> Option<u16> {
    let lo = *data.get(offset)?;
    let hi = *data.get(offset + 1)?;
    Some(u16::from_le_bytes([lo, hi]))
}

fn parse_background_movies(section: &[u8]) -> Result<BackgroundMovies, Error> {
    let count = *section.first().ok_or(Error::InvalidTables)? as usize;
    let mut cursor = 1usize;
    let mut day: [Option<String>; 3] = [None, None, None];
    let mut night: Option<String> = None;
    let mut intro: Option<String> = None;
    let mut seen = [false; 5];
    for _ in 0..count {
        let role = *section.get(cursor).ok_or(Error::InvalidTables)?;
        let len = *section.get(cursor + 1).ok_or(Error::InvalidTables)? as usize;
        if len == 0 || role as usize >= seen.len() || seen[role as usize] {
            return Err(Error::InvalidTables);
        }
        let start = cursor.checked_add(2).ok_or(Error::InvalidTables)?;
        let end = start.checked_add(len).ok_or(Error::InvalidTables)?;
        let bytes = section.get(start..end).ok_or(Error::InvalidTables)?;
        if core::str::from_utf8(bytes).is_err() {
            return Err(Error::InvalidTables);
        }
        let name = String::from(core::str::from_utf8(bytes).map_err(|_| Error::InvalidTables)?);
        seen[role as usize] = true;
        match role {
            0 => day[0] = Some(name),
            1 => day[1] = Some(name),
            2 => day[2] = Some(name),
            3 => night = Some(name),
            4 => intro = Some(name),
            _ => return Err(Error::InvalidTables),
        }
        cursor = end;
    }
    if cursor != section.len() || !seen.iter().all(|&present| present) {
        return Err(Error::InvalidTables);
    }
    let day = [
        day[0].take().ok_or(Error::InvalidTables)?,
        day[1].take().ok_or(Error::InvalidTables)?,
        day[2].take().ok_or(Error::InvalidTables)?,
    ];
    Ok(BackgroundMovies {
        day,
        night: night.ok_or(Error::InvalidTables)?,
        intro: intro.ok_or(Error::InvalidTables)?,
    })
}

fn parse_holiday_anchors(section: &[u8]) -> Result<HolidayAnchors, Error> {
    if section.len() != 4 * 10 {
        return Err(Error::InvalidTables);
    }
    let mut entries = [HolidayAnchor::default(); 4];
    for (index, chunk) in section.chunks_exact(10).enumerate() {
        let sprite = read_u16(chunk, 0).ok_or(Error::InvalidTables)?;
        let dx = read_u16(chunk, 2).ok_or(Error::InvalidTables)? as i32;
        let dy = read_u16(chunk, 4).ok_or(Error::InvalidTables)? as i32;
        let w = read_u16(chunk, 6).ok_or(Error::InvalidTables)? as i32;
        let h = read_u16(chunk, 8).ok_or(Error::InvalidTables)? as i32;
        if w <= 0 || h <= 0 {
            return Err(Error::InvalidTables);
        }
        entries[index] = HolidayAnchor {
            sprite,
            dx,
            dy,
            w,
            h,
        };
    }
    Ok(HolidayAnchors { entries })
}

fn parse_wave_tracks(section: &[u8]) -> Result<WaveFrameTracks, Error> {
    if section.len() != 3 * 8 {
        return Err(Error::InvalidTables);
    }
    let mut rows = [[0i8; 8]; 3];
    for (row_index, chunk) in section.chunks_exact(8).enumerate() {
        for (index, &byte) in chunk.iter().enumerate() {
            rows[row_index][index] = byte as i8;
        }
        let row = &rows[row_index];
        if row[7] != -1 || row[..7].iter().any(|&value| value < 0) {
            return Err(Error::InvalidTables);
        }
    }
    Ok(WaveFrameTracks { rows })
}

impl AmbientTables {
    pub fn from_tables(tables: &Tables) -> Result<Self, Error> {
        let background = parse_background_movies(
            tables
                .section(TAG_BACKGROUND_MOVIES)
                .ok_or(Error::InvalidTables)?,
        )?;
        let holiday = parse_holiday_anchors(
            tables
                .section(TAG_HOLIDAY_RECTS)
                .ok_or(Error::InvalidTables)?,
        )?;
        let wave_tracks = parse_wave_tracks(
            tables
                .section(TAG_WAVE_FRAME_TRACKS)
                .ok_or(Error::InvalidTables)?,
        )?;
        Ok(Self {
            background,
            holiday,
            wave_tracks,
        })
    }
}

#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub enum SceneMode {
    #[default]
    Default,
    Night,
    Indoor,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SceneModes {
    pub scene_mode: SceneMode,
    pub layout_variant: Option<u8>,
    pub gag_fx: bool,
    pub foam_suppressed: bool,
    pub holiday_enabled: bool,
    pub placement_mask: u16,
}

impl Default for SceneModes {
    fn default() -> Self {
        Self {
            scene_mode: SceneMode::Default,
            layout_variant: None,
            gag_fx: false,
            foam_suppressed: false,
            holiday_enabled: true,
            placement_mask: 0xFFFF,
        }
    }
}

#[derive(Clone, Debug)]
pub struct AmbientAssets {
    pub shared: BitmapSet,
    pub foam: BitmapSet,
    pub holiday: Option<BitmapSet>,
}

impl AmbientAssets {
    pub fn load(source: &dyn AssetSource, holiday_active: bool) -> Result<Self, Error> {
        let shared = crate::resource::load_bitmap(source, SHARED_BITMAP_NAME)?;
        let foam = crate::resource::load_bitmap(source, FOAM_BITMAP_NAME)?;
        let holiday = if holiday_active {
            crate::resource::load_bitmap(source, HOLIDAY_BITMAP_NAME).ok()
        } else {
            None
        };
        Ok(Self {
            shared,
            foam,
            holiday,
        })
    }
}

#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub struct WaveSlot {
    pub active: bool,
    pub x: i32,
    pub y: i32,
    pub kind: u8,
    pub period: u16,
    pub countdown: u16,
    pub track_index: u8,
}

#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub struct DrifterSlot {
    pub active: bool,
    pub x: i32,
    pub y: i32,
    pub kind: u8,
    pub period: u16,
    pub countdown: u16,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Backdrop {
    Solid,
    Movie(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SceneLayout {
    pub backdrop: Backdrop,
    pub layout_variant: u8,
    pub origin: (i32, i32),
    pub panorama_origin: (i32, i32),
    pub wave_count: u8,
    pub drifter_count: u8,
    pub foam_level: u8,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SceneBuildOutcome {
    Preloaded,
    Built(SceneLayout),
}

#[derive(Copy, Clone, Debug)]
struct PropDef {
    id: u8,
    dx: i32,
    dy: i32,
    w: i32,
    h: i32,
    frame_base: usize,
    counter: usize,
}

const PROPS_VARIANT0: [PropDef; 3] = [
    PropDef {
        id: 3,
        dx: 0x10F,
        dy: 0x132,
        w: 0x48,
        h: 0x1D,
        frame_base: 3,
        counter: 0,
    },
    PropDef {
        id: 6,
        dx: 0x16D,
        dy: 0x13F,
        w: 0x9C,
        h: 0x19,
        frame_base: 6,
        counter: 1,
    },
    PropDef {
        id: 9,
        dx: 0x207,
        dy: 0x12F,
        w: 0x41,
        h: 0x20,
        frame_base: 9,
        counter: 2,
    },
];

const PROPS_VARIANT1: [PropDef; 4] = [
    PropDef {
        id: 0x1E,
        dx: 0xEA,
        dy: 0x143,
        w: 0x78,
        h: 0x30,
        frame_base: 30,
        counter: 0,
    },
    PropDef {
        id: 0x21,
        dx: 0x170,
        dy: 0x164,
        w: 0xAB,
        h: 0x1C,
        frame_base: 33,
        counter: 1,
    },
    PropDef {
        id: 0x24,
        dx: 0x22F,
        dy: 0x143,
        w: 0x51,
        h: 0x30,
        frame_base: 36,
        counter: 2,
    },
    PropDef {
        id: 0x27,
        dx: 0x82,
        dy: 0x154,
        w: 0x61,
        h: 0x1D,
        frame_base: 39,
        counter: 0,
    },
];

#[derive(Clone, Debug)]
pub struct Ambient {
    tables: AmbientTables,
    assets: Option<AmbientAssets>,
    preloaded: bool,
    pub holiday_id: u8,
    pub modes: SceneModes,
    pub scene_origin: (i32, i32),
    pub panorama_origin: (i32, i32),
    pub foam_level: u8,
    pub wave_count: u8,
    pub drifter_count: u8,
    pub wind: i8,
    pub wave_budgets: [u8; 4],
    pub drifter_budgets: [u8; 3],
    pub waves: [WaveSlot; WAVE_SLOTS],
    pub drifters: [DrifterSlot; DRIFTER_SLOTS],
    pub prop_frames: [u8; 3],
    last_layout: Option<SceneLayout>,
}

fn foam_level_for_day(story_day: u8) -> u8 {
    let raw = story_day.saturating_sub(1);
    if raw < 1 {
        1
    } else if raw > 5 {
        5
    } else {
        raw
    }
}

fn rect_relation(x: i32, y: i32, w: i32, h: i32, rx: i32, ry: i32, rw: i32, rh: i32) -> u8 {
    let x = x as i64;
    let y = y as i64;
    let w = w as i64;
    let h = h as i64;
    let rx = rx as i64;
    let ry = ry as i64;
    let rw = rw as i64;
    let rh = rh as i64;
    let contained = if x < rx || rx + rw <= x + w || y < ry || ry + rh <= y + h {
        0
    } else {
        1
    };
    let overlap = if x + w < rx || rx + rw <= x || y + h < ry || ry + rh <= y {
        0
    } else {
        1
    };
    contained + overlap
}

fn frame_valid(frame: &Frame) -> bool {
    let Some(len) = (frame.width as usize).checked_mul(frame.height as usize) else {
        return false;
    };
    frame.width != 0 && frame.height != 0 && len == frame.pixels.len()
}

fn blit_raw(
    render: &mut Render,
    dest: BufferId,
    frame: &Frame,
    x: i32,
    y: i32,
    flags: BlitFlags,
) -> Option<Rect> {
    if !frame_valid(frame) {
        return None;
    }
    let width = render.buffers.width;
    let height = render.buffers.height;
    if width <= 0 || height <= 0 {
        return None;
    }
    let plane_len = (width as usize).checked_mul(height as usize)?;
    if render.buffers.get(dest).len() != plane_len {
        return None;
    }
    let clip = render.clip;
    let source = SourceImage {
        width: frame.width as i32,
        height: frame.height as i32,
        pixels: &frame.pixels,
    };
    blit_sprite(
        render.buffers.get_mut(dest),
        width,
        height,
        &clip,
        source,
        x,
        y,
        flags,
    )
}

fn enqueue_present(render: &mut Render, rect: Rect) -> Result<(), Error> {
    render.enqueue(
        DrawOp {
            rect,
            source: BufferId::Shown,
            dest: BufferId::Compose,
            mode: MODE_PRESENT,
        },
        0,
    )
}

fn enqueue_copy(
    render: &mut Render,
    rect: Rect,
    source: BufferId,
    dest: BufferId,
) -> Result<(), Error> {
    render.enqueue(
        DrawOp {
            rect,
            source,
            dest,
            mode: MODE_PRESENT,
        },
        0,
    )
}

fn covered(render: &Render, rect: Rect) -> bool {
    render
        .queue
        .overlap(rect, BufferId::Shown, BufferId::Compose)
}

fn rotate_prop_frames(frames: &mut [u8; 3]) {
    if frames[0] == frames[2] {
        frames[0] += 1;
    } else if frames[1] == frames[0] {
        frames[2] += 1;
    } else {
        frames[1] += 1;
    }
    for frame in frames.iter_mut() {
        if *frame > 2 {
            *frame = 0;
        }
    }
}

impl Ambient {
    pub fn new(tables: AmbientTables) -> Self {
        Self {
            tables,
            assets: None,
            preloaded: false,
            holiday_id: 0,
            modes: SceneModes::default(),
            scene_origin: (0, 0),
            panorama_origin: (0, 0),
            foam_level: 0,
            wave_count: 0,
            drifter_count: 0,
            wind: 0,
            wave_budgets: [0; 4],
            drifter_budgets: [0; 3],
            waves: [WaveSlot::default(); WAVE_SLOTS],
            drifters: [DrifterSlot::default(); DRIFTER_SLOTS],
            prop_frames: [2, 2, 2],
            last_layout: None,
        }
    }

    pub fn tables(&self) -> &AmbientTables {
        &self.tables
    }

    pub fn assets(&self) -> Option<&AmbientAssets> {
        self.assets.as_ref()
    }

    pub fn is_preloaded(&self) -> bool {
        self.preloaded
    }

    pub fn set_assets(&mut self, assets: AmbientAssets) {
        self.assets = Some(assets);
        self.preloaded = true;
    }

    pub fn last_layout(&self) -> Option<&SceneLayout> {
        self.last_layout.as_ref()
    }

    pub fn set_holiday(&mut self, holiday_id: u8) {
        self.holiday_id = holiday_id;
    }

    pub fn reset_modes(&mut self) {
        self.modes = SceneModes::default();
    }

    pub fn apply_gag_flags(&mut self, flags: u16, state: u16) {
        if flags == 0xFFFF && state == 0xFFFF {
            self.reset_modes();
            return;
        }
        if flags & 0x0200 != 0 {
            self.modes.layout_variant = Some(0);
        }
        if flags & 0x4000 != 0 {
            self.modes.foam_suppressed = true;
        }
        if flags & 0x0010 != 0 {
            self.modes.holiday_enabled = false;
        }
        if flags & 0x1000 != 0 {
            self.modes.gag_fx = true;
        }
        if flags & 0x0800 != 0 {
            self.modes.scene_mode = SceneMode::Night;
        }
        if flags & 0x2000 != 0 {
            self.modes.scene_mode = SceneMode::Indoor;
        }
        if self.modes.placement_mask == 0xFFFF && (state & 0x3F) != 0 {
            self.modes.placement_mask = 0;
        }
        if state & 0x20 == 0 {
            if state & 0x10 != 0 {
                self.modes.placement_mask = 2;
            }
        } else {
            self.modes.placement_mask = 1;
        }
        if state & 1 != 0 {
            self.modes.placement_mask |= 4;
        }
        if state & 2 != 0 {
            self.modes.placement_mask |= 8;
        }
        if state & 4 != 0 {
            self.modes.placement_mask |= 0x10;
        }
        if state & 8 != 0 {
            self.modes.placement_mask |= 0x20;
        }
    }

    pub fn preload(&mut self, source: &dyn AssetSource) -> Result<(), Error> {
        if self.preloaded {
            return Ok(());
        }
        let loaded = AmbientAssets::load(source, self.holiday_id != 0);
        match loaded {
            Ok(assets) => {
                self.assets = Some(assets);
                self.preloaded = true;
                Ok(())
            }
            Err(error) => {
                self.assets = None;
                self.wave_count = 0;
                self.drifter_count = 0;
                Err(error)
            }
        }
    }

    pub fn prop_pass(&mut self, render: &mut Render, master: &mut Master) -> Result<(), Error> {
        if self.modes.scene_mode == SceneMode::Indoor {
            return Ok(());
        }
        let Some(assets) = self.assets.take() else {
            return Ok(());
        };
        let result = self.prop_pass_inner(&assets, render, master, false, BufferId::Shown);
        self.assets = Some(assets);
        result
    }

    fn prop_pass_inner(
        &mut self,
        assets: &AmbientAssets,
        render: &mut Render,
        master: &mut Master,
        force_draw: bool,
        dest: BufferId,
    ) -> Result<(), Error> {
        let mut redraw_all = false;
        if master.prop_phase == 0 {
            master.reload_prop_phase();
            rotate_prop_frames(&mut self.prop_frames);
            redraw_all = true;
        }
        let variant = self.modes.layout_variant.unwrap_or(0) & 1;
        let defs = if variant == 1 {
            &PROPS_VARIANT1[..]
        } else {
            &PROPS_VARIANT0[..]
        };
        let origin = self.scene_origin;
        for prop in defs {
            let x = origin.0 + prop.dx;
            let y = origin.1 + prop.dy;
            let rect = Rect::new(x, y, prop.w, prop.h);
            if !(force_draw || redraw_all || covered(render, rect)) {
                continue;
            }
            let counter = self.prop_frames[prop.counter.min(2)] as usize;
            let Some(frame) = assets.shared.frames.get(prop.frame_base + counter) else {
                continue;
            };
            let _ = blit_raw(render, dest, frame, x, y, BlitFlags::default());
            enqueue_present(render, rect)?;
            if self.modes.gag_fx {
                enqueue_copy(render, rect, BufferId::Shown, BufferId::Background)?;
            }
        }
        Ok(())
    }

    pub fn foam_pass(
        &mut self,
        render: &mut Render,
        settings: &Settings,
        forced: bool,
    ) -> Result<(), Error> {
        if self.modes.scene_mode == SceneMode::Indoor {
            return Ok(());
        }
        let Some(assets) = self.assets.take() else {
            return Ok(());
        };
        let result = self.foam_pass_inner(
            &assets,
            render,
            if forced { Some(settings) } else { None },
            forced,
            forced,
            BufferId::Shown,
        );
        self.assets = Some(assets);
        result
    }

    fn foam_pass_inner(
        &mut self,
        assets: &AmbientAssets,
        render: &mut Render,
        settings: Option<&Settings>,
        forced_build: bool,
        force_draw: bool,
        dest: BufferId,
    ) -> Result<(), Error> {
        if let Some(settings) = settings {
            self.foam_level = foam_level_for_day(settings.num_days);
        }
        if self.modes.foam_suppressed {
            return Ok(());
        }
        if self.foam_level == 0 {
            return Ok(());
        }
        let Some(frame) = assets.foam.frames.get((self.foam_level - 1) as usize) else {
            return Ok(());
        };
        let variant = self.modes.layout_variant.unwrap_or(0) & 1;
        let (dx, dy) = if variant == 0 {
            (0x201, 0x10A)
        } else {
            (0x212, 0x119)
        };
        let x = self.scene_origin.0 + dx;
        let y = self.scene_origin.1 + dy;
        let rect = Rect::new(x, y, frame.width as i32, frame.height as i32);
        if !(forced_build || force_draw || covered(render, rect)) {
            return Ok(());
        }
        let _ = blit_raw(render, dest, frame, x, y, BlitFlags::default());
        enqueue_present(render, rect)?;
        if !forced_build {
            detail_pass(self, assets, render, dest, rect, true);
        }
        Ok(())
    }

    pub fn holiday_pass(&mut self, render: &mut Render, forced: bool) -> Result<(), Error> {
        if self.modes.scene_mode == SceneMode::Indoor {
            return Ok(());
        }
        let Some(assets) = self.assets.take() else {
            return Ok(());
        };
        let result = self.holiday_pass_inner(&assets, render, forced);
        self.assets = Some(assets);
        result
    }

    fn holiday_pass_inner(
        &mut self,
        assets: &AmbientAssets,
        render: &mut Render,
        forced: bool,
    ) -> Result<(), Error> {
        if self.holiday_id == 0 || self.holiday_id > 4 {
            return Ok(());
        }
        if self.modes.scene_mode == SceneMode::Indoor || !self.modes.holiday_enabled {
            return Ok(());
        }
        let Some(anchor) = self.tables.holiday.for_id(self.holiday_id) else {
            return Ok(());
        };
        let Some(holiday) = assets.holiday.as_ref() else {
            return Ok(());
        };
        let Some(frame) = holiday.frames.get(anchor.sprite as usize) else {
            return Ok(());
        };
        let x = self.scene_origin.0 + anchor.dx;
        let y = self.scene_origin.1 + anchor.dy;
        let rect = Rect::new(x, y, anchor.w, anchor.h);
        if !(forced || covered(render, rect)) {
            return Ok(());
        }
        let _ = blit_raw(render, BufferId::Shown, frame, x, y, BlitFlags::default());
        enqueue_present(render, rect)?;
        Ok(())
    }
}

fn draw_shared_raw(
    render: &mut Render,
    dest: BufferId,
    assets: &AmbientAssets,
    index: usize,
    x: i32,
    y: i32,
) {
    if let Some(frame) = assets.shared.frames.get(index) {
        let _ = blit_raw(render, dest, frame, x, y, BlitFlags::default());
    }
}

fn find_prop(variant: u8, id: u8) -> Option<PropDef> {
    let defs = if variant == 1 {
        &PROPS_VARIANT1[..]
    } else {
        &PROPS_VARIANT0[..]
    };
    defs.iter().find(|prop| prop.id == id).copied()
}

fn refresh_prop_raw(
    ambient: &Ambient,
    assets: &AmbientAssets,
    render: &mut Render,
    dest: BufferId,
    variant: u8,
    id: u8,
) {
    let Some(prop) = find_prop(variant, id) else {
        return;
    };
    let counter = ambient.prop_frames[prop.counter.min(2)] as usize;
    let Some(frame) = assets.shared.frames.get(prop.frame_base + counter) else {
        return;
    };
    let x = ambient.scene_origin.0 + prop.dx;
    let y = ambient.scene_origin.1 + prop.dy;
    let _ = blit_raw(render, dest, frame, x, y, BlitFlags::default());
}

fn detail_pass(
    ambient: &Ambient,
    assets: &AmbientAssets,
    render: &mut Render,
    dest: BufferId,
    rect: Rect,
    effect_mode: bool,
) {
    if rect.w <= 0 || rect.h <= 0 {
        return;
    }
    let saved_clip = render.clip;
    render.clip = Clip::corners(
        rect.x,
        rect.y,
        rect.x.saturating_add(rect.w).saturating_sub(1),
        rect.y.saturating_add(rect.h).saturating_sub(1),
    );
    let origin = ambient.scene_origin;
    let variant = ambient.modes.layout_variant.unwrap_or(0) & 1;
    if !effect_mode {
        if rect.y.saturating_add(rect.h) < origin.1 + 0x125
            && rect_relation(
                rect.x,
                rect.y,
                rect.w,
                rect.h,
                origin.0 + 0x1BB,
                origin.1 + 0x94,
                0x16,
                0x91,
            ) != 0
        {
            draw_shared_raw(
                render,
                dest,
                assets,
                0x0D,
                origin.0 + 0x1BB,
                origin.1 + 0x94,
            );
        }
    } else {
        if rect_relation(
            rect.x,
            rect.y,
            rect.w,
            rect.h,
            origin.0,
            origin.1 + 0xD6,
            0x280,
            0x10A,
        ) != 0
        {
            if variant == 1 {
                if rect_relation(
                    rect.x,
                    rect.y,
                    rect.w,
                    rect.h,
                    origin.0 + 0x97,
                    origin.1 + 0x148,
                    0x39,
                    0x1E,
                ) != 0
                {
                    draw_shared_raw(render, dest, assets, 2, origin.0 + 0x97, origin.1 + 0x148);
                }
                if rect_relation(
                    rect.x,
                    rect.y.saturating_add(rect.h),
                    rect.w,
                    1,
                    origin.0 + 0x82,
                    origin.1 + 0x154,
                    0x61,
                    0x1D,
                ) != 0
                {
                    refresh_prop_raw(ambient, assets, render, dest, variant, 0x27);
                }
                if rect_relation(
                    rect.x,
                    rect.y,
                    rect.w,
                    rect.h,
                    origin.0 + 0x121,
                    origin.1 + 0x117,
                    0x117,
                    0x33,
                ) != 0
                {
                    draw_shared_raw(render, dest, assets, 0, origin.0 + 0x121, origin.1 + 0x117);
                }
                if rect_relation(
                    rect.x,
                    rect.y,
                    rect.w,
                    rect.h,
                    origin.0 + 0xFA,
                    origin.1 + 0x12F,
                    0x17C,
                    0x45,
                ) != 0
                {
                    draw_shared_raw(render, dest, assets, 1, origin.0 + 0xFA, origin.1 + 0x12F);
                }
                if rect_relation(
                    rect.x,
                    rect.y.saturating_add(rect.h),
                    rect.w,
                    1,
                    origin.0 + 0xEA,
                    origin.1 + 0x143,
                    0x78,
                    0x30,
                ) != 0
                {
                    refresh_prop_raw(ambient, assets, render, dest, variant, 0x1E);
                }
                if rect_relation(
                    rect.x,
                    rect.y.saturating_add(rect.h),
                    rect.w,
                    1,
                    origin.0 + 0x170,
                    origin.1 + 0x164,
                    0xAB,
                    0x1C,
                ) != 0
                {
                    refresh_prop_raw(ambient, assets, render, dest, variant, 0x21);
                }
                if rect_relation(
                    rect.x,
                    rect.y.saturating_add(rect.h),
                    rect.w,
                    1,
                    origin.0 + 0x22F,
                    origin.1 + 0x143,
                    0x51,
                    0x30,
                ) != 0
                {
                    refresh_prop_raw(ambient, assets, render, dest, variant, 0x24);
                }
            } else {
                if rect_relation(
                    rect.x,
                    rect.y,
                    rect.w,
                    rect.h,
                    origin.0 + 0x121,
                    origin.1 + 0x117,
                    0x117,
                    0x33,
                ) != 0
                {
                    draw_shared_raw(render, dest, assets, 0, origin.0 + 0x121, origin.1 + 0x117);
                }
                if rect_relation(
                    rect.x,
                    rect.y.saturating_add(rect.h),
                    rect.w,
                    1,
                    origin.0 + 0x10F,
                    origin.1 + 0x132,
                    0x48,
                    0x1D,
                ) != 0
                {
                    refresh_prop_raw(ambient, assets, render, dest, variant, 3);
                }
                if rect_relation(
                    rect.x,
                    rect.y.saturating_add(rect.h),
                    rect.w,
                    1,
                    origin.0 + 0x16D,
                    origin.1 + 0x13F,
                    0x9C,
                    0x19,
                ) != 0
                {
                    refresh_prop_raw(ambient, assets, render, dest, variant, 6);
                }
                if rect_relation(
                    rect.x,
                    rect.y.saturating_add(rect.h),
                    rect.w,
                    1,
                    origin.0 + 0x207,
                    origin.1 + 0x12F,
                    0x41,
                    0x20,
                ) != 0
                {
                    refresh_prop_raw(ambient, assets, render, dest, variant, 9);
                }
            }
        }
        if rect_relation(
            rect.x,
            rect.y,
            rect.w,
            rect.h,
            origin.0 + 0x1BB,
            origin.1 + 0x94,
            0x16,
            0x91,
        ) != 0
        {
            draw_shared_raw(
                render,
                dest,
                assets,
                0x0D,
                origin.0 + 0x1BB,
                origin.1 + 0x94,
            );
        }
        if rect_relation(
            rect.x,
            rect.y,
            rect.w,
            rect.h,
            origin.0 + 0x16E,
            origin.1 + 0x7A,
            0x94,
            0x45,
        ) != 0
        {
            draw_shared_raw(
                render,
                dest,
                assets,
                0x0C,
                origin.0 + 0x16E,
                origin.1 + 0x7A,
            );
        }
        if rect_relation(
            rect.x,
            rect.y,
            rect.w,
            rect.h,
            origin.0 + 0x18D,
            origin.1 + 0x117,
            0x68,
            0x26,
        ) != 0
        {
            draw_shared_raw(
                render,
                dest,
                assets,
                0x0E,
                origin.0 + 0x18D,
                origin.1 + 0x117,
            );
        }
    }
    render.clip = saved_clip;
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::corpus;
    use crate::framebuffer::Framebuffer;
    use crate::palette::ZERO;
    use crate::render::DEFAULT_FLUSH_ORDER;
    use alloc::vec;
    use antics_assets::archive::Archive;
    struct ArchiveSource<'a>(&'a Archive);

    impl AssetSource for ArchiveSource<'_> {
        fn load(&self, name: &str) -> Option<&[u8]> {
            self.0.get(name).map(|record| record.payload.as_slice())
        }
    }

    struct EmptySource;

    impl AssetSource for EmptySource {
        fn load(&self, _name: &str) -> Option<&[u8]> {
            None
        }
    }

    fn archive() -> Archive {
        let map = corpus::read("RESOURCE.MAP");
        let data = corpus::read("RESOURCE.001");
        Archive::parse(&map, &data).unwrap()
    }

    fn shipped_tables() -> AmbientTables {
        AmbientTables::from_tables(&Tables::shipped_default()).unwrap()
    }

    fn ambient_with_archive(archive: &Archive, holiday: bool) -> Ambient {
        let mut ambient = Ambient::new(shipped_tables());
        let source = ArchiveSource(archive);
        ambient.set_assets(AmbientAssets::load(&source, holiday).unwrap());
        ambient
    }

    fn shipped_settings() -> Settings {
        Settings::default()
    }

    #[test]
    fn parses_shipped_ambient_tables() {
        let tables = shipped_tables();
        assert_eq!(
            tables.background.day,
            [
                String::from("OCEAN00.SCR"),
                String::from("OCEAN01.SCR"),
                String::from("OCEAN02.SCR"),
            ]
        );
        assert_eq!(tables.background.night, "NIGHT.SCR");
        assert_eq!(tables.background.intro, "INTRO.SCR");
        assert_eq!(
            tables.holiday.for_id(1),
            Some(&HolidayAnchor {
                sprite: 0,
                dx: 0x19B,
                dy: 0x12A,
                w: 40,
                h: 34,
            })
        );
        assert_eq!(
            tables.holiday.for_id(2),
            Some(&HolidayAnchor {
                sprite: 2,
                dx: 0x195,
                dy: 0x10B,
                w: 56,
                h: 65,
            })
        );
        assert_eq!(
            tables.holiday.for_id(3),
            Some(&HolidayAnchor {
                sprite: 3,
                dx: 0x16A,
                dy: 0x9B,
                w: 152,
                h: 47,
            })
        );
        assert_eq!(
            tables.holiday.for_id(4),
            Some(&HolidayAnchor {
                sprite: 1,
                dx: 0x14E,
                dy: 0x11E,
                w: 128,
                h: 48,
            })
        );
        assert_eq!(tables.holiday.for_id(0), None);
        assert_eq!(tables.holiday.for_id(5), None);
        assert_eq!(tables.wave_tracks.rows[0][0], 26);
        assert_eq!(tables.wave_tracks.rows[1][0], 22);
        assert_eq!(tables.wave_tracks.rows[2][0], 18);
        assert_eq!(tables.wave_tracks.for_type(1).unwrap()[0], 18);
        assert_eq!(tables.wave_tracks.for_type(2).unwrap()[0], 22);
        assert_eq!(tables.wave_tracks.for_type(3).unwrap()[0], 26);
        assert_eq!(tables.wave_tracks.for_type(0), None);
        for kind in 1..=3 {
            let track = tables.wave_tracks.for_type(kind).unwrap();
            assert_eq!(track[7], -1);
        }
    }

    #[test]
    fn rejects_malformed_ambient_table_sections() {
        let base = Tables::shipped_default();

        let mut tables = base.clone();
        tables.set_section(TAG_BACKGROUND_MOVIES, vec![]);
        assert_eq!(
            AmbientTables::from_tables(&tables),
            Err(Error::InvalidTables)
        );

        let mut tables = base.clone();
        tables.set_section(TAG_BACKGROUND_MOVIES, vec![1, 0, 0]);
        assert_eq!(
            AmbientTables::from_tables(&tables),
            Err(Error::InvalidTables)
        );

        let mut tables = base.clone();
        tables.set_section(TAG_BACKGROUND_MOVIES, vec![1, 5, 1, b'A']);
        assert_eq!(
            AmbientTables::from_tables(&tables),
            Err(Error::InvalidTables)
        );

        let mut tables = base.clone();
        tables.set_section(TAG_BACKGROUND_MOVIES, vec![2, 0, 1, b'A', 0, 1, b'B']);
        assert_eq!(
            AmbientTables::from_tables(&tables),
            Err(Error::InvalidTables)
        );

        let mut tables = base.clone();
        tables.set_section(TAG_BACKGROUND_MOVIES, vec![1, 0, 1, 0xFF]);
        assert_eq!(
            AmbientTables::from_tables(&tables),
            Err(Error::InvalidTables)
        );

        let mut tables = base.clone();
        tables.set_section(TAG_HOLIDAY_RECTS, vec![0; 39]);
        assert_eq!(
            AmbientTables::from_tables(&tables),
            Err(Error::InvalidTables)
        );

        let mut tables = base.clone();
        let mut zero_dim = base.section(TAG_HOLIDAY_RECTS).unwrap().to_vec();
        zero_dim[6] = 0;
        zero_dim[7] = 0;
        tables.set_section(TAG_HOLIDAY_RECTS, zero_dim);
        assert_eq!(
            AmbientTables::from_tables(&tables),
            Err(Error::InvalidTables)
        );

        let mut tables = base.clone();
        tables.set_section(TAG_WAVE_FRAME_TRACKS, vec![0; 23]);
        assert_eq!(
            AmbientTables::from_tables(&tables),
            Err(Error::InvalidTables)
        );

        let mut tables = base.clone();
        let mut bad_terminator = base.section(TAG_WAVE_FRAME_TRACKS).unwrap().to_vec();
        bad_terminator[7] = 0;
        tables.set_section(TAG_WAVE_FRAME_TRACKS, bad_terminator);
        assert_eq!(
            AmbientTables::from_tables(&tables),
            Err(Error::InvalidTables)
        );

        let mut tables = base;
        let mut early_negative = tables.section(TAG_WAVE_FRAME_TRACKS).unwrap().to_vec();
        early_negative[0] = 0xFF;
        tables.set_section(TAG_WAVE_FRAME_TRACKS, early_negative);
        assert_eq!(
            AmbientTables::from_tables(&tables),
            Err(Error::InvalidTables)
        );
    }

    #[test]
    fn preload_failure_disables_dependent_systems() {
        let mut ambient = Ambient::new(shipped_tables());
        assert_eq!(ambient.preload(&EmptySource), Err(Error::NotFound));
        assert_eq!(ambient.wave_count, 0);
        assert_eq!(ambient.drifter_count, 0);
        assert!(ambient.assets().is_none());
        assert!(!ambient.is_preloaded());
    }

    #[test]
    fn mode_flags_and_gag_modes_reset_and_apply() {
        let mut ambient = Ambient::new(shipped_tables());
        assert_eq!(ambient.modes, SceneModes::default());
        ambient.apply_gag_flags(0x0200, 0x3F);
        assert_eq!(ambient.modes.layout_variant, Some(0));
        assert_ne!(ambient.modes.placement_mask, 0xFFFF);
        ambient.apply_gag_flags(0x7000, 0x20);
        assert!(ambient.modes.foam_suppressed);
        assert!(ambient.modes.gag_fx);
        assert_eq!(ambient.modes.scene_mode, SceneMode::Indoor);
        assert_eq!(ambient.modes.placement_mask, 1);
        ambient.apply_gag_flags(0x0810, 0x10);
        assert!(!ambient.modes.holiday_enabled);
        assert_eq!(ambient.modes.scene_mode, SceneMode::Night);
        ambient.reset_modes();
        assert_eq!(ambient.modes, SceneModes::default());
        ambient.apply_gag_flags(0xFFFF, 0xFFFF);
        assert_eq!(ambient.modes, SceneModes::default());
    }

    #[test]
    fn prop_phase_advances_one_counter_and_reloads_four() {
        let archive = archive();
        let mut ambient = ambient_with_archive(&archive, false);
        ambient.modes.layout_variant = Some(0);
        ambient.scene_origin = (0, 0);
        ambient.prop_frames = [2, 2, 2];
        let mut render = Render::new(640, 480);
        let mut master = Master::default();
        let expected = [
            [0, 2, 2],
            [0, 0, 2],
            [0, 0, 0],
            [1, 0, 0],
            [1, 1, 0],
            [1, 1, 1],
            [2, 1, 1],
            [2, 2, 1],
            [2, 2, 2],
        ];
        for state in expected {
            master.prop_phase = 0;
            ambient.prop_pass(&mut render, &mut master).unwrap();
            assert_eq!(master.prop_phase, 4);
            assert_eq!(ambient.prop_frames, state);
        }

        master.prop_phase = 3;
        ambient.prop_frames = [1, 2, 0];
        ambient.prop_pass(&mut render, &mut master).unwrap();
        assert_eq!(master.prop_phase, 3);
        assert_eq!(ambient.prop_frames, [1, 2, 0]);
    }

    #[test]
    fn foam_level_maps_story_day_and_forced_draws_unconditionally() {
        for &(day, expected) in &[
            (1u8, 1u8),
            (2, 1),
            (3, 2),
            (6, 5),
            (7, 5),
            (11, 5),
            (255, 5),
        ] {
            assert_eq!(foam_level_for_day(day), expected);
            assert!((1..=5).contains(&foam_level_for_day(day)));
        }
        let archive = archive();
        let mut ambient = ambient_with_archive(&archive, false);
        ambient.modes.layout_variant = Some(0);
        ambient.scene_origin = (0, 0);
        for &(day, expected) in &[(2u8, 1u8), (4, 3), (9, 5)] {
            let mut settings = shipped_settings();
            settings.num_days = day;
            let mut render = Render::new(640, 480);
            ambient.foam_pass(&mut render, &settings, true).unwrap();
            assert_eq!(ambient.foam_level, expected);
            assert_eq!(render.queue.pending(), 1);
            let mut framebuffer = Framebuffer::new(640, 480, ZERO);
            render.flush(&DEFAULT_FLUSH_ORDER, &mut framebuffer);
            assert!(!framebuffer.dirty.is_empty());
        }
    }

    #[test]
    fn coverage_gate_controls_props_foam_and_holiday() {
        let archive = archive();
        let mut ambient = ambient_with_archive(&archive, true);
        ambient.modes.layout_variant = Some(0);
        ambient.scene_origin = (0, 0);
        ambient.foam_level = 2;

        let mut render = Render::new(640, 480);
        let mut master = Master::default();
        master.prop_phase = 1;
        ambient.prop_pass(&mut render, &mut master).unwrap();
        assert_eq!(render.queue.pending(), 0);

        ambient.prop_pass(&mut render, &mut master).unwrap();
        assert_eq!(render.queue.pending(), 0);

        let full = Rect::new(0, 0, 640, 480);
        render
            .enqueue(
                DrawOp {
                    rect: full,
                    source: BufferId::Shown,
                    dest: BufferId::Compose,
                    mode: MODE_PRESENT,
                },
                0,
            )
            .unwrap();
        ambient.prop_pass(&mut render, &mut master).unwrap();
        assert!(render.queue.pending() > 1);

        let mut render = Render::new(640, 480);
        ambient
            .foam_pass(&mut render, &shipped_settings(), false)
            .unwrap();
        assert_eq!(render.queue.pending(), 0);
        render
            .enqueue(
                DrawOp {
                    rect: full,
                    source: BufferId::Shown,
                    dest: BufferId::Compose,
                    mode: MODE_PRESENT,
                },
                0,
            )
            .unwrap();
        ambient
            .foam_pass(&mut render, &shipped_settings(), false)
            .unwrap();
        assert!(render.queue.pending() > 1);

        ambient.holiday_id = 1;
        ambient.modes.holiday_enabled = true;
        let mut render = Render::new(640, 480);
        ambient.holiday_pass(&mut render, false).unwrap();
        assert_eq!(render.queue.pending(), 0);
        render
            .enqueue(
                DrawOp {
                    rect: full,
                    source: BufferId::Shown,
                    dest: BufferId::Compose,
                    mode: MODE_PRESENT,
                },
                0,
            )
            .unwrap();
        ambient.holiday_pass(&mut render, false).unwrap();
        assert!(render.queue.pending() > 1);

        ambient.modes.holiday_enabled = false;
        let mut render = Render::new(640, 480);
        render
            .enqueue(
                DrawOp {
                    rect: full,
                    source: BufferId::Shown,
                    dest: BufferId::Compose,
                    mode: MODE_PRESENT,
                },
                0,
            )
            .unwrap();
        ambient.holiday_pass(&mut render, true).unwrap();
        assert_eq!(render.queue.pending(), 1);

        ambient.modes.holiday_enabled = true;
        ambient.holiday_id = 0;
        let mut render = Render::new(640, 480);
        ambient.holiday_pass(&mut render, true).unwrap();
        assert_eq!(render.queue.pending(), 0);

        ambient.holiday_id = 1;
        ambient.modes.scene_mode = SceneMode::Indoor;
        let mut render = Render::new(640, 480);
        ambient.holiday_pass(&mut render, true).unwrap();
        assert_eq!(render.queue.pending(), 0);
    }
}
