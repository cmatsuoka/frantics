//! Ambient scene engine: composes the backdrop (solid or movie) and
//! animates the living layers on top of it — waves, drifters, animated
//! props, foam, and holiday overlays.

use alloc::string::String;
use alloc::vec::Vec;

use antics_assets::bmp::{BitmapSet, Frame};

use crate::dirty::Rect;
use crate::error::Error;
use crate::framebuffer::Framebuffer;
use crate::host::AssetSource;
use crate::render::{
    blit_sprite, fill_rect, BlitFlags, BufferId, Clip, DrawOp, Render, SourceImage, MODE_PRESENT,
};
use crate::rng::Rng;
use crate::settings::Settings;
use crate::tables::{Tables, TAG_BACKGROUND_MOVIES, TAG_HOLIDAY_RECTS, TAG_WAVE_FRAME_TRACKS};
use crate::time::Master;

/// Names of the bitmap sets the ambient passes draw from.
pub const SHARED_BITMAP_NAME: &str = "BACKGRND.BMP";
pub const FOAM_BITMAP_NAME: &str = "MRAFT.BMP";
pub const HOLIDAY_BITMAP_NAME: &str = "HOLIDAY.BMP";

pub const WAVE_SLOTS: usize = 30;
pub const DRIFTER_SLOTS: usize = 15;
/// Concurrent-spawn budgets per wave/drifter kind.
pub const WAVE_BUDGETS: [u8; 4] = [30, 4, 2, 1];
pub const DRIFTER_BUDGETS: [u8; 3] = [8, 4, 2];
/// Ambient activity required before an empty wave slot may respawn.
pub const WAVE_ACTIVITY_THRESHOLD: u16 = 100;

/// Backdrop movie names by role: three day variants, night, and intro.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BackgroundMovies {
    pub day: [String; 3],
    pub night: String,
    pub intro: String,
}

/// Shipped backdrop movie names: three random day variants, the night
/// backdrop, and the startup intro.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct BackgroundMovieNames {
    pub day: [&'static str; 3],
    pub night: &'static str,
    pub intro: &'static str,
}

/// Shipped default backdrop movie names.
pub const DEFAULT_BACKGROUND_MOVIES: BackgroundMovieNames = BackgroundMovieNames {
    day: ["OCEAN00.SCR", "OCEAN01.SCR", "OCEAN02.SCR"],
    night: "NIGHT.SCR",
    intro: "INTRO.SCR",
};

// Role bytes naming each movie slot in the background-movies section.
const ROLE_DAY_0: u8 = 0;
const ROLE_DAY_1: u8 = 1;
const ROLE_DAY_2: u8 = 2;
const ROLE_NIGHT: u8 = 3;
const ROLE_INTRO: u8 = 4;
const ROLE_COUNT: usize = 5;

/// Encodes the section: a count, then (role, length, name) entries in role
/// order.
pub(crate) fn encode_background_movies(movies: &BackgroundMovieNames) -> Vec<u8> {
    let entries = [
        (ROLE_DAY_0, movies.day[0]),
        (ROLE_DAY_1, movies.day[1]),
        (ROLE_DAY_2, movies.day[2]),
        (ROLE_NIGHT, movies.night),
        (ROLE_INTRO, movies.intro),
    ];
    let mut out = Vec::with_capacity(1 + entries.len() * 16);
    out.push(entries.len() as u8);
    for (role, name) in entries {
        let bytes = name.as_bytes();
        out.push(role);
        out.push(bytes.len() as u8);
        out.extend_from_slice(bytes);
    }
    out
}

/// Where a holiday overlay attaches: a sprite index plus an anchor rect
/// relative to the scene origin.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub struct HolidayAnchor {
    pub sprite: u16,
    pub dx: i32,
    pub dy: i32,
    pub w: i32,
    pub h: i32,
}

/// Holiday anchors for ids 1..=4.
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

/// Shipped default holiday anchors for ids 1..=4, in id order.
pub const DEFAULT_HOLIDAY_ANCHORS: [HolidayAnchor; 4] = [
    HolidayAnchor { sprite: 0x0000, dx: 0x019b, dy: 0x012a, w: 40, h: 34 },
    HolidayAnchor { sprite: 0x0002, dx: 0x0195, dy: 0x010b, w: 56, h: 65 },
    HolidayAnchor { sprite: 0x0003, dx: 0x016a, dy: 0x009b, w: 152, h: 47 },
    HolidayAnchor { sprite: 0x0001, dx: 0x014e, dy: 0x011e, w: 128, h: 48 },
];

/// Encodes the section as four 5-word records (sprite, dx, dy, w, h).
pub(crate) fn encode_holiday_anchors(anchors: &[HolidayAnchor; 4]) -> Vec<u8> {
    let mut out = Vec::with_capacity(anchors.len() * 10);
    for anchor in anchors {
        out.extend_from_slice(&anchor.sprite.to_le_bytes());
        for value in [anchor.dx, anchor.dy, anchor.w, anchor.h] {
            let word = value.clamp(0, u16::MAX as i32) as u16;
            out.extend_from_slice(&word.to_le_bytes());
        }
    }
    out
}

/// Frame tracks per wave kind: each row lists the shared-frame indexes
/// a wave cycles through; the last entry (-1) ends the track. Rows are
/// stored in reverse kind order (row 0 is kind 3).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WaveFrameTracks {
    pub rows: [[i8; 8]; 3],
}

impl WaveFrameTracks {
    /// Track for a wave kind (1..=3), if any.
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

/// Shipped default wave frame tracks: rows in reverse kind order (row 0 is
/// kind 3), each ending in the -1 retire marker.
pub const DEFAULT_WAVE_TRACKS: WaveFrameTracks = WaveFrameTracks {
    rows: [
        [26, 27, 28, 29, 28, 27, 26, -1],
        [22, 23, 24, 25, 24, 23, 22, -1],
        [18, 19, 20, 21, 20, 19, 18, -1],
    ],
};

/// Encodes the tracks as three rows of eight signed bytes.
pub(crate) fn encode_wave_tracks(tracks: &WaveFrameTracks) -> Vec<u8> {
    let mut out = Vec::with_capacity(24);
    for row in &tracks.rows {
        for &frame in row {
            out.push(frame as u8);
        }
    }
    out
}

/// Ambient content tables decoded from the resource pack.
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
    let mut seen = [false; ROLE_COUNT];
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
            ROLE_DAY_0 => day[0] = Some(name),
            ROLE_DAY_1 => day[1] = Some(name),
            ROLE_DAY_2 => day[2] = Some(name),
            ROLE_NIGHT => night = Some(name),
            ROLE_INTRO => intro = Some(name),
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
    /// Decodes the background-movie, holiday-anchor, and wave-track
    /// sections; a missing or malformed section is an error.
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

/// Scene mode picked by gags or the director; `Indoor` skips all ambient
/// animation and draws a solid backdrop.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub enum SceneMode {
    #[default]
    Default,
    Night,
    Indoor,
}

/// Scene flags that gags and the director can override; the defaults
/// keep everything enabled.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SceneModes {
    pub scene_mode: SceneMode,
    /// `None` means the variant is coin-flipped on the next build.
    pub layout_variant: Option<u8>,
    pub gag_fx: bool,
    pub foam_suppressed: bool,
    pub holiday_enabled: bool,
    /// Bitmask restricting prop placement zones; 0xFFFF means unset.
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

/// Bitmap sets used by the ambient passes.
#[derive(Clone, Debug)]
pub struct AmbientAssets {
    pub shared: BitmapSet,
    pub foam: BitmapSet,
    pub holiday: Option<BitmapSet>,
}

impl AmbientAssets {
    /// Loads the shared and foam sets; the holiday set is loaded only
    /// when a holiday is active, and its absence is tolerated.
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

/// One wave slot. Kind 0 is a stationary glint that lapses on its
/// countdown; kinds 1-3 are sprites drifting with the wind, animated
/// through their frame track. An empty slot is inactive at (0, 0).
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

/// One drifter slot: a sprite crossing the sky with the wind, stepping
/// every `period` ticks and retiring once off-screen.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub struct DrifterSlot {
    pub active: bool,
    pub x: i32,
    pub y: i32,
    pub kind: u8,
    pub period: u16,
    pub countdown: u16,
}

/// Backdrop source: a cleared solid plane or a movie scene name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Backdrop {
    Solid,
    Movie(String),
}

/// Snapshot of a built scene, returned to the director.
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

/// Result of a scene build; the first call only preloads assets.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SceneBuildOutcome {
    /// Assets loaded; the layout is not built yet.
    Preloaded,
    /// Scene composed; carries the layout snapshot.
    Built(SceneLayout),
}

/// A static prop: placement relative to the scene origin, the shared
/// frame base, and which `prop_frames` counter animates it.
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

/// Prop tables per layout variant.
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

/// Scenery rect that suppresses wave sprites fully contained in it.
struct WaveZone {
    dx: i32,
    dy: i32,
    w: i32,
    h: i32,
}

/// Suppression zones per layout variant.
const WAVE_ZONES_VARIANT0: [WaveZone; 3] = [
    WaveZone {
        dx: 0x10F,
        dy: 0x132,
        w: 0x48,
        h: 0x1D,
    },
    WaveZone {
        dx: 0x16D,
        dy: 0x13F,
        w: 0x9C,
        h: 0x19,
    },
    WaveZone {
        dx: 0x207,
        dy: 0x12F,
        w: 0x41,
        h: 0x20,
    },
];

const WAVE_ZONES_VARIANT1: [WaveZone; 3] = [
    WaveZone {
        dx: 0xEA,
        dy: 0x143,
        w: 0x78,
        h: 0x30,
    },
    WaveZone {
        dx: 0x170,
        dy: 0x164,
        w: 0xAB,
        h: 0x1C,
    },
    WaveZone {
        dx: 0x22F,
        dy: 0x143,
        w: 0x51,
        h: 0x30,
    },
];

/// Ambient scene state: scene modes and origins, wave/drifter slots,
/// per-kind budgets, and prop animation counters.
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

/// Weighted roll: each weight spans 655 units of a 16-bit space (so one
/// weight unit is roughly one percent); returns the 1-based index of the
/// winning bucket, or 0 when a weight is zero or all buckets are exhausted.
fn dice(rng: &mut Rng, weights: &[u16]) -> u8 {
    let mut roll = rng.next_u16() as u32;
    for (index, &weight) in weights.iter().enumerate() {
        if weight == 0 {
            return 0;
        }
        let threshold = 655u32.saturating_mul(weight as u32);
        if roll < threshold {
            return (index + 1) as u8;
        }
        roll -= threshold;
    }
    0
}

/// Current ambient activity level feeding the wave-spawn gate; fixed at
/// zero, which keeps empty slots from respawning waves.
fn wave_activity_counter() -> u16 {
    0
}

/// Foam level (1..=5) for a story day, clamped.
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

/// Relation of one rect to another: 2 = fully contained, 1 = overlap,
/// 0 = disjoint.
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

/// Random point within `[base, base + jitter)`; the frame size shrinks
/// the range so sprites stay on-screen. `None` when the adjusted range
/// goes negative.
fn spawn_position(
    rng: &mut Rng,
    base_x: i32,
    base_y: i32,
    jitter_x: i32,
    jitter_y: i32,
    frame: Option<(i32, i32)>,
) -> Option<(i32, i32)> {
    let mut jx = jitter_x;
    let mut jy = jitter_y;
    if let Some((width, height)) = frame {
        jx = jx.saturating_sub(width);
        jy = jy.saturating_sub(height);
    }
    if jx < 0 || jy < 0 {
        return None;
    }
    let x = if jx == 0 {
        base_x
    } else {
        base_x.saturating_add((rng.next_u16() as i32) % jx)
    };
    let y = if jy == 0 {
        base_y
    } else {
        base_y.saturating_add((rng.next_u16() as i32) % jy)
    };
    Some((x, y))
}

/// True when the frame's declared dimensions match its pixel count.
fn frame_valid(frame: &Frame) -> bool {
    let Some(len) = (frame.width as usize).checked_mul(frame.height as usize) else {
        return false;
    };
    frame.width != 0 && frame.height != 0 && len == frame.pixels.len()
}

/// Blits a raw frame into a plane through the render clip; `None` when
/// the frame or destination plane is malformed.
pub(crate) fn blit_raw(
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

/// Queues a Shown-to-Compose present of `rect`.
pub(crate) fn enqueue_present(render: &mut Render, rect: Rect) -> Result<(), Error> {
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

/// Queues a plane-to-plane copy of `rect`.
pub(crate) fn enqueue_copy(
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

/// True when a pending present already covers `rect`, so a redraw can
/// be skipped.
fn covered(render: &Render, rect: Rect) -> bool {
    render
        .queue
        .overlap(rect, BufferId::Shown, BufferId::Compose)
}

/// Advances the next prop animation counter in round-robin order,
/// wrapping each at 3.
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

/// Picks a drifter kind for the roll, falling back through lower kinds
/// when a budget is exhausted; `None` when all are.
fn select_drifter_kind(roll: u8, budgets: &mut [u8; 3]) -> Option<usize> {
    let chain: &[usize] = match roll {
        1 => &[2, 1, 0],
        2 => &[1, 0],
        3 => &[0],
        _ => &[],
    };
    for &kind in chain {
        if budgets[kind] != 0 {
            budgets[kind] -= 1;
            return Some(kind);
        }
    }
    None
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

    /// Folds gag flag/state words into the scene modes; the all-ones
    /// pair resets everything to defaults.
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

    /// Loads the ambient bitmap sets once. On failure the wave and
    /// drifter counts are cleared so dependent passes stay quiet.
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

    /// Lazily loads the holiday bitmap when a holiday is active but its
    /// set is missing.
    fn ensure_holiday_asset(&mut self, source: &dyn AssetSource) {
        if self.holiday_id == 0 {
            return;
        }
        let needs_load = self
            .assets
            .as_ref()
            .map(|assets| assets.holiday.is_none())
            .unwrap_or(false);
        if !needs_load {
            return;
        }
        if let Ok(holiday) = crate::resource::load_bitmap(source, HOLIDAY_BITMAP_NAME) {
            if let Some(assets) = self.assets.as_mut() {
                assets.holiday = Some(holiday);
            }
        }
    }

    /// Origin chosen from the placement mask and layout variant; some
    /// mask values pin a fixed origin or narrow the jitter ranges.
    fn initial_origin(&self, rng: &mut Rng, variant: u8) -> (i32, i32) {
        let raw_mask = self.modes.placement_mask;
        let mask = if raw_mask == 0xFFFF { 0 } else { raw_mask };
        if mask & 2 == 0 {
            if mask & 1 == 0 {
                let (mut base_x, mut base_y, mut jitter_x, mut jitter_y) = if variant == 1 {
                    (0xA8u16, 0xFFu16, 0x6Fu16, 0x3Bu16)
                } else {
                    (0x43u16, 0xFFu16, 0xE2u16, 0x81u16)
                };
                if mask != 0 {
                    if mask == 0x10 || mask == 0x20 || mask == 0x30 {
                        base_y = jitter_y / 2 + 0xFF;
                    }
                    if ((mask & 4) == 0 || (mask & 0x10) == 0)
                        && ((mask & 8) == 0 || (mask & 0x20) == 0)
                    {
                        jitter_y /= 2;
                    }
                    if mask == 8 || mask == 0x20 || mask == 0x28 {
                        base_x = base_x.wrapping_add(jitter_x / 2);
                    }
                    if (((mask & 4) == 0) || ((mask & 8) == 0))
                        && (((mask & 0x10) == 0) || ((mask & 0x20) == 0))
                    {
                        jitter_x /= 2;
                    }
                }
                spawn_position(
                    rng,
                    base_x as i32,
                    base_y as i32,
                    jitter_x as i32,
                    jitter_y as i32,
                    None,
                )
                .unwrap_or((0, 0))
            } else {
                (0x11, 0x135)
            }
        } else {
            (0x121, 299)
        }
    }

    /// Resets all wave slots and restores the per-kind budgets.
    fn init_wave_table(&mut self) {
        self.wave_budgets = WAVE_BUDGETS;
        for slot in &mut self.waves {
            *slot = WaveSlot::default();
        }
    }

    /// Resets budgets, picks the wind direction, and pre-spawns
    /// drifters within budget.
    fn init_drifter_table(&mut self, assets: &AmbientAssets, rng: &mut Rng) {
        self.drifter_budgets = DRIFTER_BUDGETS;
        self.wind = if dice(rng, &[0x32]) == 0 { 1 } else { -1 };
        const KIND_IDS: [u8; 3] = [0x0F, 0x10, 0x11];
        for index in 0..DRIFTER_SLOTS {
            let mut slot = DrifterSlot::default();
            if dice(rng, &[0x1E]) != 0 {
                let roll = dice(rng, &[5, 10, 0x0F]);
                let selected = select_drifter_kind(roll, &mut self.drifter_budgets);
                if let Some(kind) = selected {
                    let id = KIND_IDS[kind] as usize;
                    let frame_dims = assets
                        .shared
                        .frames
                        .get(id)
                        .map(|frame| (frame.width as i32, frame.height as i32));
                    let spawned = spawn_position(rng, 0, 1, 0x280, 0x8B, frame_dims);
                    let period = (rng.next_u16() % 5) as u16 + 6;
                    let phase = rng.next_u16() % period;
                    if let Some((x, y)) = spawned {
                        slot = DrifterSlot {
                            active: x != 0 || y != 0,
                            x,
                            y,
                            kind: kind as u8,
                            period,
                            countdown: phase,
                        };
                    } else if let Some(budget) = self.drifter_budgets.get_mut(kind) {
                        *budget = budget.saturating_add(1);
                    }
                }
            }
            self.drifters[index] = slot;
        }
    }

    /// Composes the scene into the background plane. The first call
    /// only preloads assets and reports `Preloaded`.
    pub fn scene_build(
        &mut self,
        source: &dyn AssetSource,
        settings: &Settings,
        slot: u8,
        holiday_id: u8,
        rng: &mut Rng,
        render: &mut Render,
        framebuffer: &mut Framebuffer,
        master: &mut Master,
    ) -> Result<SceneBuildOutcome, Error> {
        self.holiday_id = holiday_id;
        if !self.preloaded {
            self.preload(source)?;
            return Ok(SceneBuildOutcome::Preloaded);
        }
        self.ensure_holiday_asset(source);
        let assets = self.assets.take().ok_or(Error::NotFound)?;
        let result = self.scene_build_inner(
            &assets,
            source,
            settings,
            slot,
            rng,
            render,
            framebuffer,
            master,
        );
        self.assets = Some(assets);
        result
    }

    fn scene_build_inner(
        &mut self,
        assets: &AmbientAssets,
        source: &dyn AssetSource,
        settings: &Settings,
        slot: u8,
        rng: &mut Rng,
        render: &mut Render,
        _framebuffer: &mut Framebuffer,
        master: &mut Master,
    ) -> Result<SceneBuildOutcome, Error> {
        let width = render.buffers.width;
        let height = render.buffers.height;
        if width <= 0 || height <= 0 {
            return Err(Error::InvalidInput);
        }
        render.clip.reset(width, height);

        let solid = !settings.background || self.modes.scene_mode == SceneMode::Indoor;
        let backdrop = if solid {
            crate::render::clear(render.buffers.get_mut(BufferId::Background), 0);
            let full = Rect::new(0, 0, width, height);
            render
                .buffers
                .copy(BufferId::Background, BufferId::Shown, full);
            Backdrop::Solid
        } else {
            let name = if self.modes.scene_mode == SceneMode::Default && slot < 12 {
                let index = (rng.next_u16() % 3) as usize;
                self.tables.background.day[index].clone()
            } else {
                self.tables.background.night.clone()
            };
            let scr = crate::resource::load_scene(source, &name)?;
            if scr.width as i32 != width || scr.height as i32 > height {
                return Err(Error::Unsupported);
            }
            let row_len = scr.width as usize;
            let expected = row_len
                .checked_mul(scr.height as usize)
                .ok_or(Error::InvalidInput)?;
            if scr.pixels.len() < expected {
                return Err(Error::InvalidInput);
            }
            let full = Rect::new(0, 0, width, height);
            crate::render::clear(render.buffers.get_mut(BufferId::Background), 0);
            {
                let background = render.buffers.get_mut(BufferId::Background);
                let width_usize = width as usize;
                for y in 0..scr.height as usize {
                    let Some(dst_start) = y.checked_mul(width_usize) else {
                        return Err(Error::InvalidInput);
                    };
                    let Some(src_start) = y.checked_mul(row_len) else {
                        return Err(Error::InvalidInput);
                    };
                    let Some(dst_end) = dst_start.checked_add(row_len) else {
                        return Err(Error::InvalidInput);
                    };
                    let Some(src_end) = src_start.checked_add(row_len) else {
                        return Err(Error::InvalidInput);
                    };
                    let Some(dst_row) = background.get_mut(dst_start..dst_end) else {
                        return Err(Error::InvalidInput);
                    };
                    let Some(src_row) = scr.pixels.get(src_start..src_end) else {
                        return Err(Error::InvalidInput);
                    };
                    dst_row.copy_from_slice(src_row);
                }
            }
            render
                .buffers
                .copy(BufferId::Background, BufferId::Shown, full);
            Backdrop::Movie(name)
        };

        if self.modes.layout_variant.is_none() {
            self.modes.layout_variant = Some((rng.next_u16() & 1) as u8);
        }
        let variant = self.modes.layout_variant.unwrap_or(0) & 1;

        let (origin_x, origin_y) = self.initial_origin(rng, variant);
        let origin_x = origin_x.wrapping_sub(0x121);
        let origin_y = origin_y.wrapping_sub(0x117);
        self.scene_origin = (origin_x, origin_y);
        self.panorama_origin = if self.modes.scene_mode == SceneMode::Indoor {
            (0, 0)
        } else {
            (origin_x.wrapping_add(1), origin_y)
        };

        if self.modes.scene_mode != SceneMode::Indoor {
            self.foam_pass_inner(
                assets,
                render,
                Some(settings),
                true,
                true,
                BufferId::Background,
            )?;
            draw_shared_raw(
                render,
                BufferId::Background,
                assets,
                0,
                origin_x + 0x121,
                origin_y + 0x117,
            );
            if variant == 1 {
                draw_shared_raw(
                    render,
                    BufferId::Background,
                    assets,
                    1,
                    origin_x + 0xFA,
                    origin_y + 0x12F,
                );
                draw_shared_raw(
                    render,
                    BufferId::Background,
                    assets,
                    2,
                    origin_x + 0x97,
                    origin_y + 0x148,
                );
            }
            master.prop_phase = 0;
            self.prop_frames = [2, 2, 2];
            self.prop_pass_inner(assets, render, master, false, BufferId::Background)?;
            draw_shared_raw(
                render,
                BufferId::Background,
                assets,
                0x0E,
                origin_x + 0x18D,
                origin_y + 0x117,
            );
            draw_shared_raw(
                render,
                BufferId::Background,
                assets,
                0x0D,
                origin_x + 0x1BB,
                origin_y + 0x94,
            );
            draw_shared_raw(
                render,
                BufferId::Background,
                assets,
                0x0C,
                origin_x + 0x16E,
                origin_y + 0x7A,
            );
        }

        let full = Rect::new(0, 0, width, height);
        render
            .buffers
            .copy(BufferId::Background, BufferId::Shown, full);
        enqueue_present(render, full)?;

        self.wave_count = if settings.waves && !self.modes.gag_fx {
            WAVE_SLOTS as u8
        } else {
            0
        };
        self.drifter_count = if settings.clouds {
            DRIFTER_SLOTS as u8
        } else {
            0
        };
        self.init_wave_table();
        self.init_drifter_table(assets, rng);

        if self.modes.scene_mode != SceneMode::Indoor {
            self.wave_pass_inner(assets, render, rng, master)?;
            self.drifter_pass_inner(assets, render, rng)?;
            self.prop_pass_inner(assets, render, master, true, BufferId::Shown)?;
            self.foam_pass_inner(assets, render, None, false, true, BufferId::Shown)?;
            self.holiday_pass_inner(assets, render, true)?;
        }

        let layout = SceneLayout {
            backdrop,
            layout_variant: variant,
            origin: self.scene_origin,
            panorama_origin: self.panorama_origin,
            wave_count: self.wave_count,
            drifter_count: self.drifter_count,
            foam_level: self.foam_level,
        };
        self.last_layout = Some(layout.clone());
        Ok(SceneBuildOutcome::Built(layout))
    }

    /// Runs the per-tick wave/prop/foam chain. The holiday overlay is
    /// drawn separately so the director can place it after the wipe
    /// sprite.
    pub fn tick(
        &mut self,
        render: &mut Render,
        framebuffer: &mut Framebuffer,
        rng: &mut Rng,
        master: &mut Master,
    ) -> Result<(), Error> {
        if self.modes.scene_mode == SceneMode::Indoor {
            return Ok(());
        }
        let Some(assets) = self.assets.take() else {
            return Ok(());
        };
        let result = self.tick_inner(&assets, render, framebuffer, rng, master);
        self.assets = Some(assets);
        result
    }

    fn tick_inner(
        &mut self,
        assets: &AmbientAssets,
        render: &mut Render,
        _framebuffer: &mut Framebuffer,
        rng: &mut Rng,
        master: &mut Master,
    ) -> Result<(), Error> {
        self.wave_pass_inner(assets, render, rng, master)?;
        if !self.modes.gag_fx {
            self.prop_pass_inner(assets, render, master, false, BufferId::Shown)?;
            self.foam_pass_inner(assets, render, None, false, false, BufferId::Shown)?;
        }
        Ok(())
    }

    /// Forces a full redraw of waves, drifters, props, and foam,
    /// ignoring coverage gating.
    pub fn forced_pass(
        &mut self,
        render: &mut Render,
        _framebuffer: &mut Framebuffer,
        rng: &mut Rng,
        master: &mut Master,
    ) -> Result<(), Error> {
        if self.modes.scene_mode == SceneMode::Indoor {
            return Ok(());
        }
        let Some(assets) = self.assets.take() else {
            return Ok(());
        };
        let result = self.forced_pass_inner(&assets, render, rng, master);
        self.assets = Some(assets);
        result
    }

    fn forced_pass_inner(
        &mut self,
        assets: &AmbientAssets,
        render: &mut Render,
        rng: &mut Rng,
        master: &mut Master,
    ) -> Result<(), Error> {
        self.wave_pass_inner(assets, render, rng, master)?;
        self.drifter_pass_inner(assets, render, rng)?;
        self.prop_pass_inner(assets, render, master, true, BufferId::Shown)?;
        self.foam_pass_inner(assets, render, None, false, true, BufferId::Shown)?;
        Ok(())
    }

    /// Redraws the holiday overlay unconditionally.
    pub fn forced_holiday(
        &mut self,
        render: &mut Render,
        _framebuffer: &mut Framebuffer,
    ) -> Result<(), Error> {
        if self.modes.scene_mode == SceneMode::Indoor {
            return Ok(());
        }
        let Some(assets) = self.assets.take() else {
            return Ok(());
        };
        let result = self.holiday_pass_inner(&assets, render, true);
        self.assets = Some(assets);
        result
    }

    /// Advances the wave pass; wave motion only steps on water ticks.
    pub fn wave_pass(
        &mut self,
        render: &mut Render,
        rng: &mut Rng,
        master: &mut Master,
    ) -> Result<(), Error> {
        if self.modes.scene_mode == SceneMode::Indoor {
            return Ok(());
        }
        let Some(assets) = self.assets.take() else {
            return Ok(());
        };
        let result = self.wave_pass_inner(&assets, render, rng, master);
        self.assets = Some(assets);
        result
    }

    fn wave_pass_inner(
        &mut self,
        assets: &AmbientAssets,
        render: &mut Render,
        rng: &mut Rng,
        master: &mut Master,
    ) -> Result<(), Error> {
        let count = (self.wave_count as usize).min(WAVE_SLOTS);
        let origin = self.scene_origin;
        let variant = self.modes.layout_variant.unwrap_or(0) & 1;
        let water_step = master.water_step == 0;
        for index in 0..count {
            let empty = {
                let slot = &self.waves[index];
                !slot.active && slot.x == 0 && slot.y == 0
            };
            if empty {
                let gate = dice(rng, &[0x23]);
                if gate != 0 && wave_activity_counter() > WAVE_ACTIVITY_THRESHOLD {
                    let roll = dice(rng, &[0x23, 5, 5, 5]);
                    match roll {
                        1 => {
                            if self.wave_budgets[0] != 0 {
                                let period = (rng.next_u16() % 0x1E) as u16 + 10;
                                let (x, y) = spawn_position(rng, 0, 0xD6, 0x280, 0x23, None)
                                    .unwrap_or((0, 0));
                                let first = rect_relation(
                                    x,
                                    y,
                                    1,
                                    1,
                                    origin.0 + 0x1BB,
                                    origin.1 + 0x94,
                                    0x16,
                                    0x91,
                                );
                                let second = rect_relation(
                                    x,
                                    y,
                                    1,
                                    1,
                                    origin.0 + 0x16E,
                                    origin.1 + 0x7A,
                                    0x94,
                                    0x45,
                                );
                                if first == 0 && second == 0 {
                                    self.wave_budgets[0] -= 1;
                                    self.waves[index] = WaveSlot {
                                        active: x != 0 || y != 0,
                                        x,
                                        y,
                                        kind: 0,
                                        period,
                                        countdown: period,
                                        track_index: 0,
                                    };
                                }
                            }
                        }
                        2 | 3 | 4 => {
                            let kind = (roll - 1) as usize;
                            if self.wave_budgets[kind] != 0 {
                                let period = dice(rng, &[0x1E, 0x32]) as u16;
                                let (base_x, base_y, jitter_x, jitter_y) = match kind {
                                    1 => (-10, 0xF9, 0x28A, 0x28),
                                    2 => (-40, 0x121, 0x2A8, 0x5D),
                                    _ => (-70, 0x17E, 0x2C6, 0x8E),
                                };
                                let (x, y) =
                                    spawn_position(rng, base_x, base_y, jitter_x, jitter_y, None)
                                        .unwrap_or((0, 0));
                                self.wave_budgets[kind] -= 1;
                                self.waves[index] = WaveSlot {
                                    active: x != 0 || y != 0,
                                    x,
                                    y,
                                    kind: kind as u8,
                                    period,
                                    countdown: period,
                                    track_index: 0,
                                };
                            }
                        }
                        _ => {}
                    }
                }
            }
            if !self.waves[index].active && self.waves[index].x == 0 && self.waves[index].y == 0 {
                continue;
            }
            let kind = self.waves[index].kind;
            if kind == 0 {
                let x = self.waves[index].x;
                let y = self.waves[index].y;
                // A glint paints a two-pixel span now and queues a
                // one-pixel present later; both land inside this rect.
                let dot = Rect::new(x, y, 2, 1);
                let width = render.buffers.width;
                let height = render.buffers.height;
                let clip = render.clip;
                let _ = fill_rect(
                    render.buffers.get_mut(BufferId::Shown),
                    width,
                    height,
                    &clip,
                    dot,
                    0x0F,
                );
                enqueue_present(render, dot)?;
                if water_step {
                    if self.waves[index].countdown == 0 {
                        let one = Rect::new(x, y, 1, 1);
                        render.enqueue(
                            DrawOp {
                                rect: one,
                                source: BufferId::Shown,
                                dest: BufferId::Compose,
                                mode: MODE_PRESENT,
                            },
                            1,
                        )?;
                        enqueue_copy(render, one, BufferId::Background, BufferId::Shown)?;
                        self.waves[index] = WaveSlot::default();
                        self.wave_budgets[0] = self.wave_budgets[0].saturating_add(1);
                    } else {
                        self.waves[index].countdown -= 1;
                    }
                }
                continue;
            }
            if water_step {
                self.waves[index].x = self.waves[index].x.saturating_add(self.wind as i32);
                if self.waves[index].countdown == 0 {
                    self.waves[index].countdown = self.waves[index].period;
                    self.waves[index].track_index = self.waves[index].track_index.saturating_add(1);
                } else {
                    self.waves[index].countdown -= 1;
                }
            }
            let track_index = self.waves[index].track_index as usize;
            let track_entry = self
                .tables
                .wave_tracks
                .for_type(kind)
                .and_then(|track| track.get(track_index))
                .copied();
            match track_entry {
                Some(value) if value >= 0 => {
                    let Some(frame) = assets.shared.frames.get(value as usize) else {
                        continue;
                    };
                    let rect = Rect::new(
                        self.waves[index].x,
                        self.waves[index].y,
                        frame.width as i32,
                        frame.height as i32,
                    );
                    let zones = if variant == 1 {
                        &WAVE_ZONES_VARIANT1[..]
                    } else {
                        &WAVE_ZONES_VARIANT0[..]
                    };
                    let suppressed = zones.iter().any(|zone| {
                        rect_relation(
                            rect.x,
                            rect.y,
                            rect.w,
                            rect.h,
                            origin.0 + zone.dx,
                            origin.1 + zone.dy,
                            zone.w,
                            zone.h,
                        ) == 2
                    });
                    if !suppressed {
                        let _ = blit_raw(
                            render,
                            BufferId::Shown,
                            frame,
                            rect.x,
                            rect.y,
                            BlitFlags::default(),
                        );
                        detail_pass(self, assets, render, BufferId::Shown, rect, true);
                        enqueue_present(render, rect)?;
                        render.enqueue(
                            DrawOp {
                                rect,
                                source: BufferId::Shown,
                                dest: BufferId::Compose,
                                mode: MODE_PRESENT,
                            },
                            1,
                        )?;
                        enqueue_copy(render, rect, BufferId::Background, BufferId::Shown)?;
                    }
                }
                _ => {
                    self.waves[index] = WaveSlot::default();
                    if let Some(budget) = self.wave_budgets.get_mut(kind as usize) {
                        *budget = budget.saturating_add(1);
                    }
                }
            }
        }
        if master.water_step == 0 {
            master.reload_water();
        }
        Ok(())
    }

    /// Spawns and moves drifters; sprites mirror against the wind and
    /// retire once off-screen.
    pub fn drifter_pass(&mut self, render: &mut Render, rng: &mut Rng) -> Result<(), Error> {
        if self.modes.scene_mode == SceneMode::Indoor {
            return Ok(());
        }
        let Some(assets) = self.assets.take() else {
            return Ok(());
        };
        let result = self.drifter_pass_inner(&assets, render, rng);
        self.assets = Some(assets);
        result
    }

    fn drifter_pass_inner(
        &mut self,
        assets: &AmbientAssets,
        render: &mut Render,
        rng: &mut Rng,
    ) -> Result<(), Error> {
        let count = (self.drifter_count as usize).min(DRIFTER_SLOTS);
        const KIND_IDS: [u8; 3] = [0x0F, 0x10, 0x11];
        let scene_width = render.buffers.width;
        for index in 0..count {
            if self.drifters[index].active {
                continue;
            }
            let roll = dice(rng, &[0x14, 0x1E, 0x32]);
            let selected = match roll {
                1 if self.drifter_budgets[2] != 0 => {
                    self.drifter_budgets[2] -= 1;
                    Some(2usize)
                }
                2 if self.drifter_budgets[1] != 0 => {
                    self.drifter_budgets[1] -= 1;
                    Some(1usize)
                }
                3 if self.drifter_budgets[0] != 0 => {
                    self.drifter_budgets[0] -= 1;
                    Some(0usize)
                }
                _ => None,
            };
            let Some(kind) = selected else {
                self.drifters[index] = DrifterSlot::default();
                continue;
            };
            let id = KIND_IDS[kind] as usize;
            let frame_dims = assets
                .shared
                .frames
                .get(id)
                .map(|frame| (frame.width as i32, frame.height as i32));
            let base_x = if self.wind == 1 { -1000 } else { scene_width };
            let spawned = spawn_position(rng, base_x, 1, 1000, 0x8B, frame_dims);
            let period = (rng.next_u16() % 5) as u16 + 6;
            match spawned {
                Some((x, y)) => {
                    self.drifters[index] = DrifterSlot {
                        active: x != 0 || y != 0,
                        x,
                        y,
                        kind: kind as u8,
                        period,
                        countdown: 0,
                    };
                }
                None => {
                    self.drifters[index] = DrifterSlot::default();
                    if let Some(budget) = self.drifter_budgets.get_mut(kind) {
                        *budget = budget.saturating_add(1);
                    }
                }
            }
        }

        for index in 0..count {
            if !self.drifters[index].active {
                continue;
            }
            if self.drifters[index].countdown == 0 {
                let kind = self.drifters[index].kind as usize;
                let frame = assets.shared.frames.get(KIND_IDS[kind.min(2)] as usize);
                if let Some(frame) = frame {
                    let rect = Rect::new(
                        self.drifters[index].x,
                        self.drifters[index].y,
                        frame.width as i32,
                        frame.height as i32,
                    );
                    enqueue_present(render, rect)?;
                    let width = frame.width as i32;
                    self.drifters[index].countdown = self.drifters[index].period;
                    self.drifters[index].x =
                        self.drifters[index].x.saturating_add(self.wind as i32);
                    let retired = if self.wind < 0 {
                        self.drifters[index].x.saturating_add(width) < 0
                    } else {
                        self.drifters[index].x > scene_width
                    };
                    if retired {
                        self.drifters[index] = DrifterSlot::default();
                        if let Some(budget) = self.drifter_budgets.get_mut(kind) {
                            *budget = budget.saturating_add(1);
                        }
                    }
                } else {
                    self.drifters[index].countdown = self.drifters[index].period;
                }
            } else {
                self.drifters[index].countdown -= 1;
            }
        }

        for index in 0..count {
            if !self.drifters[index].active {
                continue;
            }
            let kind = self.drifters[index].kind as usize;
            let Some(frame) = assets.shared.frames.get(KIND_IDS[kind.min(2)] as usize) else {
                continue;
            };
            let rect = Rect::new(
                self.drifters[index].x,
                self.drifters[index].y,
                frame.width as i32,
                frame.height as i32,
            );
            let just_moved = self.drifters[index].countdown == self.drifters[index].period;
            if just_moved || covered(render, rect) {
                if rect
                    .intersect(&Rect::new(
                        0,
                        0,
                        render.buffers.width,
                        render.buffers.height,
                    ))
                    .is_none()
                {
                    continue;
                }
                let flags = BlitFlags {
                    mirror_x: self.wind < 0,
                    mirror_y: false,
                };
                let _ = blit_raw(render, BufferId::Shown, frame, rect.x, rect.y, flags);
                enqueue_present(render, rect)?;
                enqueue_copy(render, rect, BufferId::Shown, BufferId::Background)?;
                detail_pass(self, assets, render, BufferId::Shown, rect, true);
            }
        }
        Ok(())
    }

    /// Redraws animated props when the phase counter rotates or a
    /// pending present covers them.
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

    /// Draws the foam band at the level derived from the story day.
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

    /// Draws the holiday overlay anchored to the scene origin.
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

    /// Runs the foam/splash detail pass over a rectangle in the given
    /// plane. The wipe animator uses it without the effect-mode wrapper.
    pub fn detail_at(&mut self, render: &mut Render, dest: BufferId, rect: Rect, effect: bool) {
        let Some(assets) = self.assets.take() else {
            return;
        };
        detail_pass(self, &assets, render, dest, rect, effect);
        self.assets = Some(assets);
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

/// Blits a shared-set frame at `(x, y)` when the index exists.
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

/// Redraws one prop at its current animation counter.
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

/// Clipped refresh of the scenery and prop frames overlapping `rect`.
/// `effect_mode` enables the fuller variant-specific refresh; without
/// it only the trunk overlap above the waterline is redrawn.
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
    use crate::palette::ZERO;
    use crate::render::DEFAULT_FLUSH_ORDER;
    use alloc::vec;
    use alloc::vec::Vec;
    use antics_assets::archive::Archive;
    use antics_assets::scr::Scr;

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

    struct EmptySource;

    impl AssetSource for EmptySource {
        fn load(&self, _name: &str) -> Option<&[u8]> {
            None
        }

        fn list(&self) -> Vec<String> {
            Vec::new()
        }
    }

    struct BytesSource(Vec<(String, Vec<u8>)>);

    impl AssetSource for BytesSource {
        fn load(&self, name: &str) -> Option<&[u8]> {
            self.0
                .iter()
                .find(|(key, _)| key.eq_ignore_ascii_case(name))
                .map(|(_, bytes)| bytes.as_slice())
        }

        fn list(&self) -> Vec<String> {
            self.0.iter().map(|(key, _)| key.clone()).collect()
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
    fn transition_detail_compares_sprite_and_trunk_in_scene_coordinates() {
        let archive = archive();
        let mut ambient = ambient_with_archive(&archive, false);
        let mut render = Render::new(640, 480);
        for origin in [(0, 0), (12, 20)] {
            ambient.scene_origin = origin;
            for (height, behind) in [(0x90, true), (0x91, false), (0x92, false)] {
                let rect = Rect::new(origin.0 + 0x1bb, origin.1 + 0x94, 0x16, height);
                render.buffers.get_mut(BufferId::Shown).fill(15);
                ambient.detail_at(&mut render, BufferId::Shown, rect, false);
                let frame = &ambient.assets().unwrap().shared.frames[0x0d];
                let shown = render.buffers.get(BufferId::Shown);
                let mut covered = 0;
                for y in 0..usize::from(frame.height).min(rect.h as usize) {
                    for x in 0..usize::from(frame.width).min(rect.w as usize) {
                        let pixel = frame.pixels[y * usize::from(frame.width) + x];
                        if pixel != 0 && pixel != 15 {
                            let actual = shown[(rect.y as usize + y) * 640 + rect.x as usize + x];
                            assert_eq!(actual, if behind { pixel } else { 15 });
                            covered += 1;
                        }
                    }
                }
                assert!(covered > 0);
                assert_eq!(shown[(rect.y as usize - 1) * 640 + rect.x as usize], 15);
            }
        }
    }

    fn build_from_preloaded(
        ambient: &mut Ambient,
        archive: &Archive,
        settings: &Settings,
        slot: u8,
        holiday: u8,
        rng: &mut Rng,
    ) -> (SceneLayout, Render, Framebuffer, Master) {
        let source = ArchiveSource(archive);
        let mut render = Render::new(640, 480);
        let mut framebuffer = Framebuffer::new(640, 480, ZERO);
        let mut master = Master::default();
        let outcome = ambient
            .scene_build(
                &source,
                settings,
                slot,
                holiday,
                rng,
                &mut render,
                &mut framebuffer,
                &mut master,
            )
            .unwrap();
        match outcome {
            SceneBuildOutcome::Built(layout) => (layout, render, framebuffer, master),
            SceneBuildOutcome::Preloaded => panic!("expected full layout"),
        }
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
    fn scene_build_preloads_once_then_lays_out() {
        let archive = archive();
        let source = ArchiveSource(&archive);
        let mut ambient = Ambient::new(shipped_tables());
        let mut settings = shipped_settings();
        settings.background = false;
        settings.waves = false;
        settings.clouds = false;
        ambient.modes.layout_variant = Some(0);
        ambient.modes.placement_mask = 2;
        let mut rng = Rng::new();
        let mut render = Render::new(640, 480);
        let mut framebuffer = Framebuffer::new(640, 480, ZERO);
        let mut master = Master::default();
        assert_eq!(
            ambient
                .scene_build(
                    &source,
                    &settings,
                    5,
                    0,
                    &mut rng,
                    &mut render,
                    &mut framebuffer,
                    &mut master,
                )
                .unwrap(),
            SceneBuildOutcome::Preloaded
        );
        assert!(ambient.is_preloaded());
        let outcome = ambient
            .scene_build(
                &source,
                &settings,
                5,
                0,
                &mut rng,
                &mut render,
                &mut framebuffer,
                &mut master,
            )
            .unwrap();
        assert!(matches!(outcome, SceneBuildOutcome::Built(_)));
    }

    #[test]
    fn scene_build_composes_scenery_into_background_plane() {
        let archive = archive();
        let mut settings = shipped_settings();
        settings.waves = false;
        settings.clouds = false;
        let mut ambient = ambient_with_archive(&archive, false);
        ambient.modes.layout_variant = Some(0);
        ambient.modes.placement_mask = 2;
        let mut rng = Rng::new();
        let (layout, render, _, _) =
            build_from_preloaded(&mut ambient, &archive, &settings, 5, 0, &mut rng);
        assert!(matches!(layout.backdrop, Backdrop::Movie(_)));
        let background = render.buffers.get(BufferId::Background);
        let shown = render.buffers.get(BufferId::Shown);
        assert_eq!(background, shown);
        let frame = ambient
            .assets()
            .unwrap()
            .shared
            .frames
            .get(0x0C)
            .expect("scenery frame");
        let anchor_x = layout.origin.0 + 0x16E;
        let anchor_y = layout.origin.1 + 0x7A;
        let mut found = false;
        for row in 0..frame.height as usize {
            for col in 0..frame.width as usize {
                let pixel = frame.pixels[row * frame.width as usize + col];
                if pixel == 0 {
                    continue;
                }
                let index =
                    (anchor_y + row as i32) as usize * 640 + (anchor_x + col as i32) as usize;
                assert_eq!(background[index], pixel);
                assert_eq!(shown[index], pixel);
                found = true;
                break;
            }
            if found {
                break;
            }
        }
        assert!(found, "scenery frame has no opaque pixel");
    }

    #[test]
    fn backdrop_selection_follows_settings_mode_and_slot() {
        let archive = archive();
        let source = ArchiveSource(&archive);
        let mut settings = shipped_settings();
        settings.waves = false;
        settings.clouds = false;

        let mut ambient = ambient_with_archive(&archive, false);
        let expected_index = {
            let mut probe = Rng::new();
            (probe.next_u16() % 3) as usize
        };
        let mut rng = Rng::new();
        let (day_layout, _, _, _) =
            build_from_preloaded(&mut ambient, &archive, &settings, 5, 0, &mut rng);
        assert_eq!(
            day_layout.backdrop,
            Backdrop::Movie(ambient.tables().background.day[expected_index].clone())
        );
        assert!(
            matches!(day_layout.backdrop, Backdrop::Movie(ref name) if name.starts_with("OCEAN"))
        );

        let mut ambient = ambient_with_archive(&archive, false);
        let mut rng = Rng::new();
        let (evening_layout, _, _, _) =
            build_from_preloaded(&mut ambient, &archive, &settings, 12, 0, &mut rng);
        assert_eq!(
            evening_layout.backdrop,
            Backdrop::Movie(String::from("NIGHT.SCR"))
        );

        let mut ambient = ambient_with_archive(&archive, false);
        ambient.modes.scene_mode = SceneMode::Night;
        ambient.modes.layout_variant = Some(0);
        ambient.modes.placement_mask = 2;
        let mut rng = Rng::new();
        let (night_layout, _, _, _) =
            build_from_preloaded(&mut ambient, &archive, &settings, 5, 0, &mut rng);
        assert_eq!(
            night_layout.backdrop,
            Backdrop::Movie(String::from("NIGHT.SCR"))
        );

        let mut ambient = ambient_with_archive(&archive, false);
        let mut no_background = settings.clone();
        no_background.background = false;
        ambient.modes.layout_variant = Some(1);
        ambient.modes.placement_mask = 2;
        let mut rng = Rng::new();
        let (solid_layout, render, framebuffer, _) =
            build_from_preloaded(&mut ambient, &archive, &no_background, 5, 0, &mut rng);
        assert_eq!(solid_layout.backdrop, Backdrop::Solid);
        assert_eq!(render.clip, Clip::full(640, 480));
        assert_eq!(solid_layout.origin, (0, 20));
        assert_eq!(solid_layout.panorama_origin, (1, 20));
        let _ = framebuffer;

        let mut ambient = ambient_with_archive(&archive, false);
        ambient.modes.scene_mode = SceneMode::Indoor;
        ambient.modes.layout_variant = Some(0);
        ambient.modes.placement_mask = 2;
        let mut rng = Rng::new();
        let (indoor_layout, _, indoor_framebuffer, _) =
            build_from_preloaded(&mut ambient, &archive, &settings, 5, 0, &mut rng);
        assert_eq!(indoor_layout.backdrop, Backdrop::Solid);
        assert_eq!(indoor_layout.panorama_origin, (0, 0));
        assert!(indoor_framebuffer.pixels.iter().all(|&pixel| pixel == 0));
        let _ = source;
    }

    #[test]
    fn layout_coin_flip_uses_one_bit_when_unset() {
        let archive = archive();
        let mut settings = shipped_settings();
        settings.background = false;
        settings.waves = false;
        settings.clouds = false;
        let expected = (Rng::new().next_u16() & 1) as u8;
        let mut ambient = ambient_with_archive(&archive, false);
        ambient.modes.layout_variant = None;
        ambient.modes.placement_mask = 2;
        let mut rng = Rng::new();
        let (layout, _, _, _) =
            build_from_preloaded(&mut ambient, &archive, &settings, 5, 0, &mut rng);
        assert_eq!(layout.layout_variant, expected);
        assert_eq!(ambient.modes.layout_variant, Some(expected));

        ambient.modes.layout_variant = Some(1);
        let (layout, _, _, _) =
            build_from_preloaded(&mut ambient, &archive, &settings, 5, 0, &mut rng);
        assert_eq!(layout.layout_variant, 1);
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

    #[test]
    fn g9_faithful_gate_never_spawns_waves() {
        let archive = archive();
        let mut settings = shipped_settings();
        settings.waves = true;
        settings.clouds = false;
        let mut ambient = ambient_with_archive(&archive, false);
        let mut rng = Rng::new();
        let mut render = Render::new(640, 480);
        let mut framebuffer = Framebuffer::new(640, 480, ZERO);
        let mut master = Master::default();
        let source = ArchiveSource(&archive);
        let outcome = ambient
            .scene_build(
                &source,
                &settings,
                5,
                0,
                &mut rng,
                &mut render,
                &mut framebuffer,
                &mut master,
            )
            .unwrap();
        assert!(matches!(outcome, SceneBuildOutcome::Built(_)));
        assert_eq!(ambient.wave_count, WAVE_SLOTS as u8);
        assert_eq!(ambient.wave_budgets, WAVE_BUDGETS);
        assert!(ambient.waves.iter().all(|slot| !slot.active));

        for _ in 0..64 {
            master.fire();
            ambient
                .tick(&mut render, &mut framebuffer, &mut rng, &mut master)
                .unwrap();
            assert!(ambient.waves.iter().all(|slot| !slot.active));
            assert_eq!(ambient.wave_budgets, WAVE_BUDGETS);
            assert_eq!(ambient.wave_count, WAVE_SLOTS as u8);
        }

        let mut settings = shipped_settings();
        settings.waves = true;
        let mut ambient = ambient_with_archive(&archive, false);
        ambient.modes.gag_fx = true;
        let mut rng = Rng::new();
        let mut render = Render::new(640, 480);
        let mut framebuffer = Framebuffer::new(640, 480, ZERO);
        let mut master = Master::default();
        let outcome = ambient
            .scene_build(
                &source,
                &settings,
                5,
                0,
                &mut rng,
                &mut render,
                &mut framebuffer,
                &mut master,
            )
            .unwrap();
        assert!(matches!(outcome, SceneBuildOutcome::Built(_)));
        assert_eq!(ambient.wave_count, 0);
    }

    #[test]
    fn type_zero_wave_draws_each_pass_and_restores_on_expiry() {
        let archive = archive();
        let mut ambient = ambient_with_archive(&archive, false);
        ambient.modes.layout_variant = Some(0);
        ambient.scene_origin = (0, 0);
        ambient.wave_count = 1;
        ambient.wave_budgets = WAVE_BUDGETS;
        ambient.wave_budgets[0] -= 1;
        ambient.waves[0] = WaveSlot {
            active: true,
            x: 100,
            y: 200,
            kind: 0,
            period: 30,
            countdown: 5,
            track_index: 0,
        };
        let mut rng = Rng::new();
        let mut render = Render::new(640, 480);
        let mut master = Master::default();
        master.water_step = 1;
        ambient
            .wave_pass(&mut render, &mut rng, &mut master)
            .unwrap();
        {
            let shown = render.buffers.get(BufferId::Shown);
            assert_eq!(shown[200 * 640 + 100], 0x0F);
            assert_eq!(shown[200 * 640 + 101], 0x0F);
        }
        assert_eq!(render.queue.pending(), 1);
        assert_eq!(ambient.waves[0].countdown, 5);

        master.water_step = 0;
        ambient.waves[0].countdown = 0;
        let queued = render.queue.pending();
        ambient
            .wave_pass(&mut render, &mut rng, &mut master)
            .unwrap();
        assert!(!ambient.waves[0].active);
        assert_eq!(ambient.wave_budgets, WAVE_BUDGETS);
        assert_eq!(render.queue.pending(), queued + 3);

        let mut framebuffer = Framebuffer::new(640, 480, ZERO);
        render.flush(&DEFAULT_FLUSH_ORDER, &mut framebuffer);
        assert!(!framebuffer.dirty.is_empty());
    }

    #[test]
    fn drifter_kind_selection_falls_back_on_exhausted_budgets() {
        let mut budgets = [1, 1, 1];
        assert_eq!(select_drifter_kind(1, &mut budgets), Some(2));
        assert_eq!(budgets, [1, 1, 0]);

        let mut budgets = [1, 1, 0];
        assert_eq!(select_drifter_kind(1, &mut budgets), Some(1));
        assert_eq!(budgets, [1, 0, 0]);

        let mut budgets = [1, 0, 0];
        assert_eq!(select_drifter_kind(1, &mut budgets), Some(0));
        assert_eq!(budgets, [0, 0, 0]);

        let mut budgets = [1, 1, 1];
        assert_eq!(select_drifter_kind(2, &mut budgets), Some(1));
        assert_eq!(budgets, [1, 0, 1]);

        let mut budgets = [1, 0, 1];
        assert_eq!(select_drifter_kind(2, &mut budgets), Some(0));
        assert_eq!(budgets, [0, 0, 1]);

        let mut budgets = [1, 1, 1];
        assert_eq!(select_drifter_kind(3, &mut budgets), Some(0));
        assert_eq!(budgets, [0, 1, 1]);

        let mut budgets = [0, 1, 1];
        assert_eq!(select_drifter_kind(3, &mut budgets), None);
        assert_eq!(budgets, [0, 1, 1]);

        let mut budgets = [0, 0, 0];
        for roll in 0..=3 {
            assert_eq!(select_drifter_kind(roll, &mut budgets), None);
        }
        assert_eq!(budgets, [0, 0, 0]);
    }

    #[test]
    fn drifter_phase_invariants_and_step() {
        let archive = archive();
        let mut settings = shipped_settings();
        settings.waves = false;
        settings.clouds = true;
        let mut ambient = ambient_with_archive(&archive, false);
        let mut rng = Rng::new();
        let (layout, mut render, _, _) =
            build_from_preloaded(&mut ambient, &archive, &settings, 5, 0, &mut rng);
        assert_eq!(layout.drifter_count, DRIFTER_SLOTS as u8);
        assert!(ambient.wind == 1 || ambient.wind == -1);
        let mut active_counts = [0usize; 3];
        for slot in &ambient.drifters {
            if slot.active {
                assert!(slot.kind <= 2);
                assert!((6..=10).contains(&slot.period));
                assert!(slot.countdown <= slot.period);
                assert!(slot.x != 0 || slot.y != 0);
                active_counts[slot.kind as usize] += 1;
            }
        }
        for kind in 0..3 {
            assert_eq!(
                active_counts[kind] + ambient.drifter_budgets[kind] as usize,
                DRIFTER_BUDGETS[kind] as usize
            );
        }

        ambient.drifter_count = 1;
        ambient.drifters[0] = DrifterSlot {
            active: true,
            x: 100,
            y: 50,
            kind: 0,
            period: 6,
            countdown: 0,
        };
        ambient.wind = 1;
        let mut rng = Rng::new();
        ambient.drifter_pass(&mut render, &mut rng).unwrap();
        assert!(ambient.drifters[0].active);
        assert_eq!(ambient.drifters[0].x, 101);
        assert_eq!(ambient.drifters[0].countdown, 6);
        assert!(render.queue.pending() > 0);
    }

    #[test]
    fn malformed_frames_and_assets_are_guarded() {
        let archive = archive();
        let source = ArchiveSource(&archive);
        let assets = AmbientAssets::load(&source, true).unwrap();
        let mut tables = shipped_tables();
        tables.holiday.entries[0].sprite = u16::MAX;
        let mut ambient = Ambient::new(tables);
        ambient.set_assets(assets);
        ambient.scene_origin = (0, 0);
        ambient.holiday_id = 1;
        ambient.modes.layout_variant = Some(0);
        let mut render = Render::new(640, 480);
        ambient.holiday_pass(&mut render, true).unwrap();
        assert_eq!(render.queue.pending(), 0);

        let bad = BytesSource(vec![
            (String::from("BACKGRND.BMP"), vec![1, 2, 3]),
            (String::from("MRAFT.BMP"), vec![4, 5, 6]),
        ]);
        let mut ambient = Ambient::new(shipped_tables());
        assert!(ambient.preload(&bad).is_err());
        assert_eq!(ambient.wave_count, 0);
        assert_eq!(ambient.drifter_count, 0);
    }

    #[test]
    fn custom_table_names_drive_the_generic_scene_build() {
        let archive = archive();
        let source = ArchiveSource(&archive);
        let mut blob_tables = Tables::shipped_default();
        let mut movies = Vec::new();
        movies.push(5u8);
        for (role, name) in [
            (0u8, "CUSTOM0.SCR"),
            (1, "CUSTOM1.SCR"),
            (2, "CUSTOM2.SCR"),
            (3, "CUSTOMNIGHT.SCR"),
            (4, "CUSTOMINTRO.SCR"),
        ] {
            movies.push(role);
            movies.push(name.len() as u8);
            movies.extend_from_slice(name.as_bytes());
        }
        blob_tables.set_section(TAG_BACKGROUND_MOVIES, movies);

        let mut entries = Vec::new();
        entries.extend_from_slice(&archive.get("BACKGRND.BMP").unwrap().payload);
        entries.extend_from_slice(&archive.get("MRAFT.BMP").unwrap().payload);
        entries.extend_from_slice(&archive.get("HOLIDAY.BMP").unwrap().payload);
        let mut custom_source = Vec::new();
        custom_source.push((String::from("CUSTOM0.SCR"), {
            let scr = Scr::parse(&archive.get("OCEAN00.SCR").unwrap().payload).unwrap();
            scr.encode().unwrap()
        }));
        custom_source.push((String::from("CUSTOM1.SCR"), {
            let scr = Scr::parse(&archive.get("OCEAN01.SCR").unwrap().payload).unwrap();
            scr.encode().unwrap()
        }));
        custom_source.push((String::from("CUSTOM2.SCR"), {
            let scr = Scr::parse(&archive.get("OCEAN02.SCR").unwrap().payload).unwrap();
            scr.encode().unwrap()
        }));
        custom_source.push((String::from("CUSTOMNIGHT.SCR"), {
            let scr = Scr::parse(&archive.get("NIGHT.SCR").unwrap().payload).unwrap();
            scr.encode().unwrap()
        }));
        custom_source.push((String::from("CUSTOMINTRO.SCR"), {
            let scr = Scr::parse(&archive.get("INTRO.SCR").unwrap().payload).unwrap();
            scr.encode().unwrap()
        }));
        custom_source.push((
            String::from(SHARED_BITMAP_NAME),
            archive.get(SHARED_BITMAP_NAME).unwrap().payload.clone(),
        ));
        custom_source.push((
            String::from(FOAM_BITMAP_NAME),
            archive.get(FOAM_BITMAP_NAME).unwrap().payload.clone(),
        ));
        custom_source.push((
            String::from(HOLIDAY_BITMAP_NAME),
            archive.get(HOLIDAY_BITMAP_NAME).unwrap().payload.clone(),
        ));
        let custom = BytesSource(custom_source);
        let tables = AmbientTables::from_tables(&blob_tables).unwrap();
        assert_eq!(tables.background.day[0], "CUSTOM0.SCR");
        let mut ambient = Ambient::new(tables);
        let mut settings = shipped_settings();
        settings.waves = false;
        settings.clouds = false;
        ambient.modes.layout_variant = Some(0);
        ambient.modes.placement_mask = 2;
        let mut rng = Rng::new();
        let mut render = Render::new(640, 480);
        let mut framebuffer = Framebuffer::new(640, 480, ZERO);
        let mut master = Master::default();
        assert_eq!(
            ambient
                .scene_build(
                    &custom,
                    &settings,
                    5,
                    0,
                    &mut rng,
                    &mut render,
                    &mut framebuffer,
                    &mut master,
                )
                .unwrap(),
            SceneBuildOutcome::Preloaded
        );
        let outcome = ambient
            .scene_build(
                &custom,
                &settings,
                12,
                0,
                &mut rng,
                &mut render,
                &mut framebuffer,
                &mut master,
            )
            .unwrap();
        match outcome {
            SceneBuildOutcome::Built(layout) => assert_eq!(
                layout.backdrop,
                Backdrop::Movie(String::from("CUSTOMNIGHT.SCR"))
            ),
            _ => panic!("expected scene layout"),
        }
        let _ = source;
    }

    #[test]
    fn drifter_init_refunds_budget_when_spawn_position_fails() {
        let archive = archive();
        let mut ambient = ambient_with_archive(&archive, false);
        let assets = ambient.assets().unwrap().clone();

        let mut oversized = assets.clone();
        for id in [0x0F_usize, 0x10, 0x11] {
            let frame = &mut oversized.shared.frames[id];
            frame.width = 700;
            frame.height = 200;
        }
        let mut rng = Rng::new();
        ambient.init_drifter_table(&oversized, &mut rng);
        assert_eq!(ambient.drifter_budgets, DRIFTER_BUDGETS);
        assert!(ambient
            .drifters
            .iter()
            .all(|slot| *slot == DrifterSlot::default()));

        let mut rng = Rng::new();
        ambient.init_drifter_table(&assets, &mut rng);
        assert!(ambient.drifters.iter().any(|slot| slot.active));
        assert_ne!(ambient.drifter_budgets, DRIFTER_BUDGETS);
    }

    #[test]
    fn drifter_pass_refunds_budget_when_spawn_position_fails() {
        let archive = archive();
        let mut ambient = ambient_with_archive(&archive, false);
        let assets = ambient.assets().unwrap().clone();

        let mut oversized = assets.clone();
        for id in [0x0F_usize, 0x10, 0x11] {
            let frame = &mut oversized.shared.frames[id];
            frame.width = 700;
            frame.height = 200;
        }
        ambient.set_assets(oversized);
        ambient.drifter_count = DRIFTER_SLOTS as u8;
        ambient.drifter_budgets = DRIFTER_BUDGETS;
        ambient.wind = -1;
        let mut rng = Rng::new();
        let mut render = Render::new(640, 480);
        ambient.drifter_pass(&mut render, &mut rng).unwrap();
        assert_eq!(ambient.drifter_budgets, DRIFTER_BUDGETS);
        assert!(ambient
            .drifters
            .iter()
            .all(|slot| *slot == DrifterSlot::default()));
        assert_eq!(render.queue.pending(), 0);

        ambient.set_assets(assets);
        ambient.drifter_budgets = DRIFTER_BUDGETS;
        let mut rng = Rng::new();
        let mut render = Render::new(640, 480);
        ambient.drifter_pass(&mut render, &mut rng).unwrap();
        assert!(ambient.drifters.iter().any(|slot| slot.active));
        assert_ne!(ambient.drifter_budgets, DRIFTER_BUDGETS);
    }
}
