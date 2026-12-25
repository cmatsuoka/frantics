use alloc::vec::Vec;

use antics_assets::bmp::{BitmapSet, Frame};
use antics_assets::ttm::{Ttm, TtmPage, TtmRecord};

use crate::dirty::Rect;
use crate::error::Error;
use crate::palette::Palette;
use crate::render::BlitFlags;
use crate::rng::Rng;

pub const FRAME_SLOTS: usize = 6;
pub const PALETTE_SLOTS: usize = 6;
pub const CAPTURE_SLOTS: usize = 12;
pub const RESOURCE_SLOTS: usize = 6;
pub const TEXT_SLOTS: usize = 9;

pub const DEFAULT_WIDTH: i32 = 640;
pub const DEFAULT_HEIGHT: i32 = 480;
pub const DEFAULT_DISPLAY_MODE: u8 = 3;
pub const DEFAULT_DEPTH: u8 = 2;

pub const OP_RESOURCE_1101: u16 = 0x1101;
pub const OP_RESOURCE_1111: u16 = 0x1111;
pub const OP_ALIAS_TEXT: u16 = 0xC051;
pub const OP_ALIAS_DRAW: u16 = 0xC061;

const OP_PAGE_END: u16 = 0x0FF0;

const MAX_RUN_DEPTH: u32 = 256;

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct SpawnEntry {
    pub class: u16,
    pub id: u16,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct SpriteRegistration {
    pub key: u16,
    pub id: u16,
    pub page: u16,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PageEntry {
    pub spawn: Option<SpawnEntry>,
    pub records: Vec<TtmRecord>,
}

impl PageEntry {
    pub fn from_page(page: &TtmPage) -> Self {
        let spawn = page.records.first().and_then(spawn_entry);
        Self {
            spawn,
            records: page.records.clone(),
        }
    }
}

fn spawn_entry(record: &TtmRecord) -> Option<SpawnEntry> {
    let TtmRecord::Words { opcode, payload } = record else {
        return None;
    };
    if *opcode != OP_RESOURCE_1101 && *opcode != OP_RESOURCE_1111 {
        return None;
    }
    if payload.len() < 2 {
        return None;
    }
    Some(SpawnEntry {
        class: *opcode,
        id: u16::from_le_bytes([payload[0], payload[1]]),
    })
}

#[derive(Clone, Debug)]
pub struct FrameSlot {
    pub name: Vec<u8>,
    pub bitmap: BitmapSet,
}

impl FrameSlot {
    pub fn alternate(&self) -> bool {
        self.bitmap.overlay.is_some()
    }
}

#[derive(Copy, Clone, Debug)]
pub struct FrameEntry<'a> {
    pub frame: &'a Frame,
    pub alternate: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CaptureSlot {
    pub rect: Rect,
    pub pixels: Option<Vec<u8>>,
}

impl CaptureSlot {
    pub fn is_present(&self) -> bool {
        self.pixels.is_some()
    }

    pub fn release(&mut self) {
        self.pixels = None;
    }
}

#[derive(Clone, Debug)]
pub struct TtmObject {
    pub key: u16,
    pub name: Vec<u8>,
    pub page_count: u16,
    pages: Vec<Option<PageEntry>>,
    spawns: Vec<SpriteRegistration>,
    pub frame_slots: [Option<FrameSlot>; FRAME_SLOTS],
    pub palette_slots: [Option<Palette>; PALETTE_SLOTS],
    pub captures: [CaptureSlot; CAPTURE_SLOTS],
    pub resource_cells: [bool; RESOURCE_SLOTS],
    pub held_draws: Vec<SpriteDraw>,
    pub slot_versions: [u32; FRAME_SLOTS],
}

impl TtmObject {
    pub fn parse(key: u16, name: &[u8], payload: &[u8]) -> Result<Self, Error> {
        let ttm = Ttm::parse(payload)?;
        Ok(Self::from_ttm(key, name, ttm))
    }

    pub fn from_ttm(key: u16, name: &[u8], ttm: Ttm) -> Self {
        let pages = ttm.pages.into_iter().map(Some).collect();
        Self::from_pages(key, name, ttm.page_count, pages)
    }

    pub fn from_pages(key: u16, name: &[u8], page_count: u16, pages: Vec<Option<TtmPage>>) -> Self {
        let count = page_count as usize;
        let mut table = Vec::with_capacity(count);
        let mut spawns = Vec::new();
        for index in 0..count {
            let entry = pages.get(index).and_then(|page| page.as_ref()).map(|page| {
                let entry = PageEntry::from_page(page);
                for record in &entry.records {
                    if let TtmRecord::Words { opcode, payload } = record {
                        if *opcode == OP_RESOURCE_1111 && payload.len() >= 2 {
                            spawns.push(SpriteRegistration {
                                key,
                                id: u16::from_le_bytes([payload[0], payload[1]]),
                                page: index as u16,
                            });
                        }
                    }
                }
                // The legacy page-leading bind form packs the sprite id in
                // the opcode's high byte.
                if let Some(TtmRecord::Words { opcode, .. }) = entry.records.first() {
                    if *opcode == 0x1183 {
                        spawns.push(SpriteRegistration {
                            key,
                            id: *opcode >> 8,
                            page: index as u16,
                        });
                    }
                }
                entry
            });
            table.push(entry);
        }
        Self {
            key,
            name: name.to_vec(),
            page_count,
            pages: table,
            spawns,
            frame_slots: core::array::from_fn(|_| None),
            palette_slots: core::array::from_fn(|_| None),
            captures: core::array::from_fn(|_| CaptureSlot::default()),
            resource_cells: [false; RESOURCE_SLOTS],
            held_draws: Vec::new(),
            slot_versions: [0; FRAME_SLOTS],
        }
    }

    pub fn page_entry(&self, page: i32) -> Option<&PageEntry> {
        if page < 0 {
            return None;
        }
        self.pages.get(page as usize).and_then(Option::as_ref)
    }

    pub fn page_records(&self, page: i32) -> Option<&[TtmRecord]> {
        self.page_entry(page).map(|entry| entry.records.as_slice())
    }

    pub fn spawns(&self) -> &[SpriteRegistration] {
        &self.spawns
    }

    pub fn lookup(&self, id: u16) -> i32 {
        for index in 0..self.page_count as usize {
            let Some(entry) = self.pages.get(index).and_then(Option::as_ref) else {
                return -1;
            };
            if let Some(spawn) = entry.spawn {
                if spawn.id == id {
                    return index as i32;
                }
            }
        }
        -1
    }

    pub fn frame_slot(&self, slot: u16) -> Option<&FrameSlot> {
        self.frame_slots.get(slot as usize).and_then(Option::as_ref)
    }

    pub fn frame(&self, slot: u16, sub: u16) -> Option<&Frame> {
        self.frame_slot(slot)
            .and_then(|cell| cell.bitmap.frames.get(sub as usize))
    }

    pub fn frame_entry(&self, slot: u16, sub: u16) -> Option<FrameEntry<'_>> {
        let cell = self.frame_slot(slot)?;
        let frame = cell.bitmap.frames.get(sub as usize)?;
        Some(FrameEntry {
            frame,
            alternate: cell.alternate(),
        })
    }

    fn invalidate_slot_slot(&mut self, slot: u16) {
        if let Some(version) = self.slot_versions.get_mut(slot as usize) {
            *version = version.wrapping_add(1);
        }
        self.held_draws.retain(|draw| draw.slot != slot);
    }

    pub fn load_bitmap_slot(&mut self, slot: u16, name: Vec<u8>, bitmap: BitmapSet) -> bool {
        let Some(cell) = self.frame_slots.get_mut(slot as usize) else {
            return false;
        };
        *cell = Some(FrameSlot { name, bitmap });
        self.invalidate_slot_slot(slot);
        true
    }

    pub fn free_bitmap_slot(&mut self, slot: u16) -> bool {
        let Some(cell) = self.frame_slots.get_mut(slot as usize) else {
            return false;
        };
        let had = cell.is_some();
        *cell = None;
        if had {
            self.invalidate_slot_slot(slot);
        }
        had
    }

    pub fn palette_slot(&self, slot: u16) -> Option<Palette> {
        self.palette_slots
            .get(slot as usize)
            .and_then(|entry| *entry)
    }

    pub fn set_palette_slot(&mut self, slot: u16, palette: Palette) -> bool {
        let Some(cell) = self.palette_slots.get_mut(slot as usize) else {
            return false;
        };
        *cell = Some(palette);
        true
    }

    pub fn free_palette_slot(&mut self, slot: u16) -> Option<Palette> {
        let cell = self.palette_slots.get_mut(slot as usize)?;
        cell.take()
    }

    pub fn capture_slot(&self, slot: u16) -> Option<&CaptureSlot> {
        self.captures.get(slot as usize)
    }

    pub fn capture(&mut self, slot: u16, rect: Rect, pixels: Vec<u8>) -> bool {
        let Some(cell) = self.captures.get_mut(slot as usize) else {
            return false;
        };
        cell.rect = rect;
        cell.pixels = Some(pixels);
        true
    }

    pub fn restore_capture(&self, slot: u16) -> Option<&CaptureSlot> {
        self.captures
            .get(slot as usize)
            .filter(|cell| cell.pixels.is_some())
    }

    pub fn free_capture(&mut self, slot: u16) -> bool {
        let Some(cell) = self.captures.get_mut(slot as usize) else {
            return false;
        };
        let had = cell.pixels.is_some();
        cell.release();
        had
    }

    pub fn resource_cell(&self, slot: u16) -> bool {
        self.resource_cells
            .get(slot as usize)
            .copied()
            .unwrap_or(false)
    }

    pub fn set_resource_cell(&mut self, slot: u16, value: bool) -> bool {
        let Some(cell) = self.resource_cells.get_mut(slot as usize) else {
            return false;
        };
        *cell = value;
        true
    }
}

#[derive(Clone, Debug, Default)]
pub struct ObjectRegistry {
    objects: Vec<TtmObject>,
}

impl ObjectRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn clear(&mut self) {
        self.objects.clear();
    }

    pub fn len(&self) -> usize {
        self.objects.len()
    }

    pub fn is_empty(&self) -> bool {
        self.objects.is_empty()
    }

    pub fn objects(&self) -> &[TtmObject] {
        &self.objects
    }

    pub fn push(&mut self, object: TtmObject) -> usize {
        self.objects.push(object);
        self.objects.len() - 1
    }

    pub fn load(&mut self, key: u16, name: &[u8], payload: &[u8]) -> Result<usize, Error> {
        let object = TtmObject::parse(key, name, payload)?;
        Ok(self.push(object))
    }

    pub fn register_ttm(&mut self, key: u16, name: &[u8], ttm: Ttm) -> usize {
        self.push(TtmObject::from_ttm(key, name, ttm))
    }

    pub fn get(&self, key: u16) -> Option<&TtmObject> {
        self.objects.iter().find(|object| object.key == key)
    }

    pub fn get_mut(&mut self, key: u16) -> Option<&mut TtmObject> {
        self.objects.iter_mut().find(|object| object.key == key)
    }

    pub fn remove(&mut self, key: u16) -> bool {
        if let Some(index) = self.objects.iter().position(|object| object.key == key) {
            self.objects.remove(index);
            true
        } else {
            false
        }
    }

    pub fn tick_node(
        &mut self,
        node: &mut TtmNode,
        state: &mut TtmState,
        host: &mut dyn TtmHost,
        rng: &mut Rng,
        frame_counter: u32,
    ) -> NodeTick {
        let Some(object) = self.get_mut(node.object_key) else {
            return NodeTick::default();
        };
        tick_node(object, node, state, host, rng, frame_counter)
    }
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Layer {
    Compose,
    Shown,
    Background,
}

impl Layer {
    pub fn from_selector(selector: u16) -> Self {
        match selector {
            0 => Self::Compose,
            1 => Self::Shown,
            2 => Self::Background,
            _ => Self::Shown,
        }
    }
}

pub trait TtmHost {
    fn load_backdrop(&mut self, name: &[u8]) -> bool {
        let _ = name;
        false
    }

    fn load_bitmap(&mut self, name: &[u8]) -> Option<BitmapSet> {
        let _ = name;
        None
    }

    fn load_palette(&mut self, name: &[u8]) -> Option<Palette> {
        let _ = name;
        None
    }

    fn publish_palette(&mut self, palette: Palette) {
        let _ = palette;
    }

    fn release_palette(&mut self, palette: Option<Palette>) {
        let _ = palette;
    }

    fn play_sound(&mut self, id: u16) {
        let _ = id;
    }

    fn present_rect(&mut self, rect: Rect) {
        let _ = rect;
    }

    // The default blit primitive: publish the shown rect now, publish it
    // again one flush later (after the optional background restore has
    // cleaned the working buffer), so a moving blit erases its own trail.
    fn default_blit(&mut self, rect: Rect, restore: bool) {
        let _ = restore;
        self.present_rect(rect);
    }

    fn blit_frame(&mut self, frame: &Frame, x: i32, y: i32, flags: BlitFlags) -> Option<Rect> {
        let _ = (frame, x, y, flags);
        None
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
        let _ = (frame, x, y, w, h, flags);
        None
    }

    fn draw_pixel(&mut self, x: i32, y: i32, color: u8) {
        let _ = (x, y, color);
    }

    fn draw_line(&mut self, x0: i32, y0: i32, x1: i32, y1: i32, color: u8) {
        let _ = (x0, y0, x1, y1, color);
    }

    fn draw_rect(&mut self, rect: Rect, color: u8, filled: bool, fill_color: u8) {
        let _ = (rect, color, filled, fill_color);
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
        let _ = (cx, cy, radius, color, filled, fill_color);
    }

    fn capture_region(&mut self, rect: Rect) -> Option<Vec<u8>> {
        let _ = rect;
        None
    }

    fn restore_region(&mut self, rect: Rect, pixels: &[u8]) {
        let _ = (rect, pixels);
    }

    fn copy_layers(&mut self, rect: Rect, source: Layer, dest: Layer) {
        let _ = (rect, source, dest);
    }

    fn refresh_full(&mut self) {}

    fn commit(&mut self) {}

    fn set_clip(&mut self, left: i32, top: i32, right: i32, bottom: i32) {
        let _ = (left, top, right, bottom);
    }

    fn draw_text(&mut self, x: i32, y: i32, text: &[u8], fg: u8, bg: u8) {
        let _ = (x, y, text, fg, bg);
    }

    fn open_file(&mut self, name: &[u8]) -> bool {
        let _ = name;
        true
    }

    fn close_file(&mut self) {}

    fn run_file(&mut self) {}

    fn refresh_file(&mut self) {}

    fn select_resource(&mut self, index: u16) {
        let _ = index;
    }
}

#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub struct StoredClip {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
    pub enabled: bool,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct SpriteDraw {
    pub slot: u16,
    pub frame: u16,
    pub x: i32,
    pub y: i32,
    pub scaled: bool,
    pub w: i32,
    pub h: i32,
    pub flags: BlitFlags,
}

#[derive(Clone, Debug)]
pub struct TtmNode {
    pub object_key: u16,
    pub payload: u16,
    pub base_page: i32,
    pub pending_page: i32,
    pub current_page: i32,
    pub last_armed: i32,
    pub marker: bool,
    pub idle_latch: bool,
    pub play_state: u8,
    pub node_type: u8,
    pub countdown: u16,
    pub retire_deadline: u32,
    pub interval: i32,
    pub deadline: u32,
    pub bitmap_slot: u16,
    pub palette_slot: u16,
    pub resource_select: u16,
    pub aux_slot: u16,
    pub font_slot: u16,
    pub motion_word: u16,
    pub saved_color: u16,
    pub pen_fg: u8,
    pub pen_bg: u8,
    pub clip: StoredClip,
    pub held_draws: Vec<SpriteDraw>,
    pub seed_draws: Vec<SpriteDraw>,
    pub seed_versions: [u32; FRAME_SLOTS],
}

impl TtmNode {
    pub fn new(object_key: u16, payload: u16, page: i32) -> Self {
        Self::with_state(object_key, payload, page, 1, 0)
    }

    pub fn with_state(
        object_key: u16,
        payload: u16,
        page: i32,
        play_state: u8,
        node_type: u8,
    ) -> Self {
        Self {
            object_key,
            payload,
            base_page: page,
            pending_page: -1,
            current_page: page,
            last_armed: -1,
            marker: false,
            idle_latch: false,
            play_state,
            node_type,
            countdown: 0,
            retire_deadline: 0,
            interval: 0,
            deadline: 0,
            bitmap_slot: 0,
            palette_slot: 0,
            resource_select: 0,
            aux_slot: 0,
            font_slot: 0,
            motion_word: 0,
            saved_color: 0,
            pen_fg: 0,
            pen_bg: 0,
            clip: StoredClip::default(),
            held_draws: Vec::new(),
            seed_draws: Vec::new(),
            seed_versions: [0; FRAME_SLOTS],
        }
    }
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct NodeTick {
    pub ran: bool,
    pub executed_page: Option<i32>,
    pub finished: bool,
    pub advanced: bool,
    pub current_page: i32,
}

impl Default for NodeTick {
    fn default() -> Self {
        Self {
            ran: false,
            executed_page: None,
            finished: false,
            advanced: false,
            current_page: -1,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PublishedPalette {
    pub key: u16,
    pub slot: u16,
    pub palette: Palette,
}

#[derive(Clone, Debug)]
pub struct TtmState {
    pub canvas_width: i32,
    pub canvas_height: i32,
    pub display_mode: u8,
    pub depth: u8,
    pub nest_count: u16,
    pub special_origin: (u16, u16),
    pub panorama_origin: (u16, u16),
    pub reposition: bool,
    pub lookup: i32,
    pub interval: i32,
    pub screen_refresh: bool,
    pub default_blit_suppressed: bool,
    pub effects_enable: bool,
    pub pen_fg: u8,
    pub pen_bg: u8,
    pub saved_color: u16,
    pub published_palette: Option<PublishedPalette>,
    pub active_file: Option<Vec<u8>>,
    pub text_slots: [Vec<u8>; TEXT_SLOTS],
    pub staging_a: Vec<u8>,
    pub staging_b: Vec<u8>,
    pub deferred_load: bool,
    pub scroll_offset: u32,
    pub row_cull_bound: i32,
    pub drawn_draws: Vec<SpriteDraw>,
}

impl Default for TtmState {
    fn default() -> Self {
        Self {
            canvas_width: DEFAULT_WIDTH,
            canvas_height: DEFAULT_HEIGHT,
            display_mode: DEFAULT_DISPLAY_MODE,
            depth: DEFAULT_DEPTH,
            nest_count: 0,
            special_origin: (0, 0),
            panorama_origin: (0, 0),
            reposition: false,
            lookup: -1,
            interval: -1,
            screen_refresh: false,
            default_blit_suppressed: false,
            effects_enable: false,
            pen_fg: 0,
            pen_bg: 0,
            saved_color: 0,
            published_palette: None,
            active_file: None,
            text_slots: core::array::from_fn(|_| Vec::new()),
            staging_a: Vec::new(),
            staging_b: Vec::new(),
            deferred_load: false,
            scroll_offset: 0,
            row_cull_bound: 0,
            drawn_draws: Vec::new(),
        }
    }
}

impl TtmState {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn set_panorama_origin(&mut self, x: u16, y: u16) {
        self.panorama_origin = (x, y);
    }

    pub fn text_slot(&self, index: usize) -> &[u8] {
        self.text_slots.get(index).map(Vec::as_slice).unwrap_or(&[])
    }
}

fn sign_extend(word: u16) -> i32 {
    (word as i16) as i32
}

fn word_at(payload: &[u8], index: usize) -> Option<u16> {
    let start = index.checked_mul(2)?;
    let bytes = payload.get(start..start.checked_add(2)?)?;
    Some(u16::from_le_bytes([bytes[0], bytes[1]]))
}

fn record_opcode(record: &TtmRecord) -> u16 {
    match record {
        TtmRecord::Words { opcode, .. }
        | TtmRecord::Array { opcode, .. }
        | TtmRecord::String { opcode, .. } => *opcode,
    }
}

fn default_blit(host: &mut dyn TtmHost, state: &TtmState, x: i32, y: i32, w: i32, h: i32) {
    if state.default_blit_suppressed || w <= 0 || h <= 0 {
        return;
    }
    host.default_blit(Rect::new(x, y, w, h), state.display_mode > 2);
}

fn seed_current(object: &TtmObject, versions: &[u32; FRAME_SLOTS], draw: &SpriteDraw) -> bool {
    match (
        object.slot_versions.get(draw.slot as usize),
        versions.get(draw.slot as usize),
    ) {
        (Some(current), Some(recorded)) => current == recorded,
        _ => false,
    }
}

fn replay_draws(
    host: &mut dyn TtmHost,
    state: &TtmState,
    object: &TtmObject,
    draws: &[SpriteDraw],
) {
    for draw in draws {
        if let Some(entry) = object.frame_entry(draw.slot, draw.frame) {
            if draw.scaled {
                host.blit_frame_scaled(entry.frame, draw.x, draw.y, draw.w, draw.h, draw.flags);
                default_blit(host, state, draw.x, draw.y, draw.w, draw.h);
            } else {
                host.blit_frame(entry.frame, draw.x, draw.y, draw.flags);
                default_blit(
                    host,
                    state,
                    draw.x,
                    draw.y,
                    entry.frame.width as i32,
                    entry.frame.height as i32 + 2,
                );
            }
        }
    }
}

fn present_fill_rect(host: &mut dyn TtmHost, rect: Rect) {
    if !rect.is_empty() {
        host.present_rect(rect);
    }
}

fn is_a_window(opcode: u16) -> bool {
    opcode & 0xF000 == 0xA000
}

fn apply_gate_origins(
    state: &TtmState,
    opcode: u16,
    x: &mut u16,
    y: &mut u16,
    p2: &mut u16,
    p3: &mut u16,
) {
    if state.nest_count != 0 && is_a_window(opcode) {
        let (ox, oy) = state.special_origin;
        match opcode {
            0xA0A4 => {
                *x = x.wrapping_add(ox);
                *y = y.wrapping_add(oy);
                *p2 = p2.wrapping_add(ox);
                *p3 = p3.wrapping_add(oy);
            }
            0xA601 | 0xAF1F | 0xAF2F => {}
            _ => {
                *x = x.wrapping_add(ox);
                *y = y.wrapping_add(oy);
            }
        }
    }
    let (px, py) = state.panorama_origin;
    if (px != 0 || py != 0) && (is_a_window(opcode) || opcode == 0x4004 || opcode == 0x4204) {
        match opcode {
            0x4004 | 0xA0A4 => {
                *x = x.wrapping_add(px);
                *y = y.wrapping_add(py);
                *p2 = p2.wrapping_add(px);
                *p3 = p3.wrapping_add(py);
            }
            0xA601 | 0xAF1F | 0xAF2F => {}
            _ => {
                *x = x.wrapping_add(px);
                *y = y.wrapping_add(py);
            }
        }
    }
}

fn extract_record(record: &TtmRecord) -> (u16, [Option<u16>; 7], Option<Vec<u8>>) {
    let mut opcode = record_opcode(record);
    if opcode == 0x1301 {
        opcode = OP_ALIAS_TEXT;
    } else if opcode == 0x1311 {
        opcode = OP_ALIAS_DRAW;
    }
    let mut words = [None; 7];
    if let TtmRecord::Words { payload, .. } = record {
        for (index, slot) in words.iter_mut().enumerate() {
            *slot = word_at(payload, index);
        }
    }
    let text = match record {
        TtmRecord::String { text, .. } => Some(text.clone()),
        _ => None,
    };
    (opcode, words, text)
}

pub fn run_page_stream(
    object: &mut TtmObject,
    node: &mut TtmNode,
    state: &mut TtmState,
    host: &mut dyn TtmHost,
    rng: &mut Rng,
    page: i32,
) -> bool {
    run_page_stream_at(object, node, state, host, rng, page, 0)
}

fn run_page_stream_at(
    object: &mut TtmObject,
    node: &mut TtmNode,
    state: &mut TtmState,
    host: &mut dyn TtmHost,
    rng: &mut Rng,
    page: i32,
    depth: u32,
) -> bool {
    if depth > MAX_RUN_DEPTH {
        return false;
    }
    let Some(count) = object.page_records(page).map(<[TtmRecord]>::len) else {
        return false;
    };
    let idle = node.idle_latch;
    state.lookup = -1;
    let mut regs = [0u16; 7];
    for index in 0..count {
        let Some(record) = object
            .page_records(page)
            .and_then(|records| records.get(index))
        else {
            break;
        };
        let (opcode, words, text) = extract_record(record);
        if opcode == OP_PAGE_END {
            break;
        }
        for (reg, word) in regs.iter_mut().zip(words) {
            if let Some(word) = word {
                *reg = word;
            }
        }
        let mut x = regs[0];
        let mut y = regs[1];
        let mut p2 = regs[2];
        let mut p3 = regs[3];
        let p4 = regs[4];
        let p5 = regs[5];
        let p6 = regs[6];
        apply_gate_origins(state, opcode, &mut x, &mut y, &mut p2, &mut p3);
        let text = text.as_deref().unwrap_or(&[]);

        if opcode & 0xF000 == 0xC000 {
            if !idle {
                match opcode {
                    0xC01F => state.staging_a = text.to_vec(),
                    0xC02F => state.staging_b = text.to_vec(),
                    0xC051 => host.play_sound(x),
                    _ => {}
                }
            }
        } else if opcode & 0xF000 == 0xA000 {
            a_class_effect(
                opcode, x, y, p2, p3, p4, p5, p6, idle, object, node, state, host,
            );
        } else {
            let handled = main_dispatch(
                opcode, x, y, p2, p3, p4, p5, p6, text, idle, object, node, state, host, rng, depth,
            );
            if !handled {
                f1xx_fallback(opcode, text, state);
            }
        }

        if is_a_window(opcode) {
            a_window_stage(opcode, x, y, p2, p3, p4, p5, p6, object, state, host);
        }
    }
    if state.screen_refresh {
        if state.display_mode > 2 {
            host.refresh_full();
        }
        state.screen_refresh = false;
    }
    true
}

#[allow(clippy::too_many_arguments)]
fn main_dispatch(
    opcode: u16,
    x: u16,
    y: u16,
    p2: u16,
    p3: u16,
    p4: u16,
    p5: u16,
    p6: u16,
    text: &[u8],
    idle: bool,
    object: &mut TtmObject,
    node: &mut TtmNode,
    state: &mut TtmState,
    host: &mut dyn TtmHost,
    rng: &mut Rng,
    depth: u32,
) -> bool {
    match opcode {
        0x0010 => {}
        0x0020 => {
            if !idle {
                state.screen_refresh = true;
                host.commit();
            }
        }
        0x0070 => {
            if !idle {
                let slot = node.palette_slot;
                let held = object.free_palette_slot(slot);
                if state
                    .published_palette
                    .as_ref()
                    .is_some_and(|entry| entry.key == object.key && entry.slot == slot)
                {
                    state.published_palette = None;
                }
                host.release_palette(held);
            }
        }
        0x0080 => {
            if !idle {
                object.free_bitmap_slot(node.bitmap_slot);
            }
        }
        0x0090 => {
            if !idle {
                object.set_resource_cell(node.resource_select, false);
            }
        }
        0x00C0 => {
            if !idle {
                object.free_capture(node.aux_slot);
            }
        }
        0x00E0 => {
            if !idle && state.active_file.is_some() {
                host.close_file();
                state.active_file = None;
            }
        }
        0x0110 => state.reposition = true,
        0x0400 => {}
        0x0500 => state.default_blit_suppressed = true,
        0x0510 => state.default_blit_suppressed = false,
        0x1011 => {}
        0x1021 => state.interval = sign_extend(x),
        0x1031 => node.motion_word = x,
        0x1041 => {
            state.saved_color = x;
            node.saved_color = x;
        }
        0x1051 => node.bitmap_slot = x,
        0x1061 => {
            node.palette_slot = x;
            if !idle {
                match object.palette_slot(x) {
                    Some(palette) => {
                        state.published_palette = Some(PublishedPalette {
                            key: object.key,
                            slot: x,
                            palette,
                        });
                        host.publish_palette(palette);
                    }
                    None => state.published_palette = None,
                }
            }
        }
        0x1071 => {
            node.resource_select = x;
            host.select_resource(x);
        }
        0x1101 | 0x1111 | 0x5005 => {}
        0x1121 => node.aux_slot = x,
        0x1201 => state.lookup = object.lookup(x),
        0x2002 => {
            state.pen_fg = x as u8;
            state.pen_bg = y as u8;
            node.pen_fg = x as u8;
            node.pen_bg = y as u8;
        }
        0x2012 => {
            if !idle {
                state.deferred_load = true;
            }
        }
        0x2022 => {
            if !idle {
                let lo = x as i32;
                let hi = y as i32;
                let span = hi.saturating_sub(lo);
                let value = if span > 0 {
                    let modulus = (span as u32).min(u16::MAX as u32 + 1) as u16;
                    let roll = rng.next_u16() as u32;
                    (lo.wrapping_add((roll % modulus.max(1) as u32) as i32)) as u16
                } else {
                    x
                };
                state.interval = sign_extend(value);
            }
        }
        0x2032 => {
            if !idle && state.active_file.is_some() {
                host.run_file();
            }
        }
        0x2302 | 0x2312 | 0x2322 | 0x2402 | 0x4136 => {}
        0x3003 => {
            state.nest_count = state.nest_count.saturating_add(1);
            state.special_origin = (x, y);
            let was_clear = !state.reposition;
            let target = object.lookup(p2);
            let _ = run_page_stream_at(object, node, state, host, rng, target, depth + 1);
            if was_clear && state.reposition {
                state.reposition = false;
            }
            state.nest_count = state.nest_count.saturating_sub(1);
        }
        0x3103 => {
            if !idle {
                default_blit(host, state, 0, 0, state.canvas_width, state.canvas_height);
            }
        }
        0x4004 => {
            let left = sign_extend(x);
            let top = sign_extend(y);
            let right = sign_extend(p2);
            let bottom = sign_extend(p3);
            node.clip = StoredClip {
                left,
                top,
                right,
                bottom,
                enabled: true,
            };
            host.set_clip(left, top, right, bottom);
        }
        0x4114 => {
            if !idle {
                if let Some(entry) = &state.published_palette {
                    host.publish_palette(entry.palette);
                }
                host.refresh_full();
            }
        }
        0x4124 => {
            if !idle {
                if let Some(entry) = &state.published_palette {
                    host.publish_palette(entry.palette);
                }
                host.refresh_full();
            }
        }
        0x4204 => {
            if !idle && state.display_mode > 2 {
                present_fill_rect(
                    host,
                    Rect::new(
                        sign_extend(x),
                        sign_extend(y),
                        sign_extend(p2),
                        sign_extend(p3),
                    ),
                );
            }
        }
        0x4214 => {}
        0xB000 => {
            if !idle {
                state.scroll_offset = 0;
                let mut bound = 0;
                if let Some(cell) = object.frame_slot(node.bitmap_slot) {
                    for frame in &cell.bitmap.frames {
                        bound = bound.max(frame.width as i32);
                    }
                }
                state.row_cull_bound = bound;
            }
        }
        0xB013 => {
            let mut drew = false;
            if let Some(cell) = object.frame_slot(node.bitmap_slot) {
                let mut row_y = state.canvas_height - state.scroll_offset as i32;
                for frame in &cell.bitmap.frames {
                    if row_y > state.canvas_height {
                        break;
                    }
                    if -state.row_cull_bound < row_y {
                        host.blit_frame(frame, sign_extend(p2), row_y, BlitFlags::default());
                        default_blit(
                            host,
                            state,
                            sign_extend(p2),
                            row_y,
                            frame.width as i32,
                            frame.height as i32,
                        );
                        drew = true;
                    }
                    row_y = row_y
                        .wrapping_add(sign_extend(x))
                        .wrapping_add(frame.height as i32);
                }
            }
            state.scroll_offset = state.scroll_offset.wrapping_add(y as u32);
            if !drew {
                state.reposition = true;
            }
        }
        0xB606 => {
            if !idle {
                let rect = Rect::new(
                    sign_extend(x),
                    sign_extend(y),
                    sign_extend(p2),
                    sign_extend(p3),
                );
                let source = Layer::from_selector(p4);
                let dest = Layer::from_selector(p5);
                if source != dest && !rect.is_empty() {
                    host.copy_layers(rect, source, dest);
                    host.present_rect(rect);
                }
            }
        }
        0xF01F => {
            if !idle {
                host.load_backdrop(text);
                state.screen_refresh = true;
                host.commit();
            }
        }
        0xF02F => {
            if !idle {
                let slot = node.bitmap_slot;
                object.free_bitmap_slot(slot);
                if let Some(bitmap) = host.load_bitmap(text) {
                    object.load_bitmap_slot(slot, text.to_vec(), bitmap);
                }
            }
        }
        0xF04F => {
            if !idle {
                // only the cell store is observable: the surrounding
                // release/select calls are empty and the string is unread
                object.set_resource_cell(node.resource_select, true);
            }
        }
        0xF05F => {
            if !idle {
                let slot = node.palette_slot;
                let old = object.free_palette_slot(slot);
                host.release_palette(old);
                match host.load_palette(text) {
                    Some(palette) => {
                        object.set_palette_slot(slot, palette);
                        state.published_palette = Some(PublishedPalette {
                            key: object.key,
                            slot,
                            palette,
                        });
                        host.publish_palette(palette);
                    }
                    None => state.published_palette = None,
                }
            }
        }
        0xF08F => {
            if !idle {
                if state.active_file.is_some() {
                    host.close_file();
                    state.active_file = None;
                }
                if host.open_file(text) {
                    state.active_file = Some(text.to_vec());
                }
            }
        }
        _ => return false,
    }
    let _ = (p6, p4, p5);
    true
}

fn f1xx_fallback(opcode: u16, text: &[u8], state: &mut TtmState) {
    if !(0xF10F..=0xF19F).contains(&opcode) {
        return;
    }
    let index = ((opcode - 0xF10F) >> 4) as usize;
    if index >= TEXT_SLOTS {
        return;
    }
    let source: &[u8] = if opcode & 0xF == 0xF { text } else { &[] };
    state.text_slots[index].clear();
    state.text_slots[index].extend_from_slice(source);
    for slot in state.text_slots.iter_mut().skip(index + 1) {
        slot.clear();
    }
}

#[allow(clippy::too_many_arguments)]
fn a_class_effect(
    opcode: u16,
    x: u16,
    y: u16,
    p2: u16,
    p3: u16,
    p4: u16,
    p5: u16,
    p6: u16,
    idle: bool,
    object: &mut TtmObject,
    node: &mut TtmNode,
    state: &mut TtmState,
    host: &mut dyn TtmHost,
) {
    match opcode {
        0xA002 => {
            host.draw_pixel(sign_extend(x), sign_extend(y), state.pen_fg);
            host.present_rect(Rect::new(sign_extend(x), sign_extend(y), 1, 1));
        }
        0xA0A4 => {
            let x0 = sign_extend(x);
            let y0 = sign_extend(y);
            let x1 = sign_extend(p2);
            let y1 = sign_extend(p3);
            host.draw_line(x0, y0, x1, y1, state.pen_fg);
            let left = x0.min(x1);
            let top = y0.min(y1);
            let width = (x0 - x1).abs() + 1;
            let height = (y0 - y1).abs() + 1;
            host.present_rect(Rect::new(left, top, width, height));
        }
        0xA104 | 0xA114 => {
            let rect = Rect::new(
                sign_extend(x),
                sign_extend(y),
                sign_extend(p2),
                sign_extend(p3),
            );
            let filled = opcode == 0xA104 && p2 >= 2 && p3 >= 2;
            host.draw_rect(rect, state.pen_fg, filled, state.pen_bg);
            host.present_rect(rect);
        }
        0xA404 | 0xA424 => {
            let radius = sign_extend(p3) >> 1;
            let cx = sign_extend(x) + radius;
            let cy = sign_extend(y) + radius;
            host.draw_ellipse(cx, cy, radius, state.pen_fg, true, state.pen_bg);
            host.present_rect(Rect::new(
                sign_extend(x),
                sign_extend(y),
                sign_extend(p3),
                sign_extend(p3),
            ));
        }
        0xA504 | 0xA506 | 0xA514 | 0xA516 | 0xA524 | 0xA526 | 0xA534 | 0xA536 | 0xA5A7 => {
            let subtype = ((opcode >> 4) & 0xF) as u8;
            if (opcode & 0xF) != 7 {
                if let Some(entry) = object.frame_entry(p3, p2) {
                    let scaled = (opcode & 0xF) == 6;
                    let flags = if scaled {
                        BlitFlags {
                            mirror_x: subtype & 2 != 0,
                            mirror_y: subtype & 1 != 0,
                        }
                    } else {
                        let horizontal = subtype & 2 != 0;
                        let vertical = subtype & 1 != 0 && !(entry.alternate && horizontal);
                        BlitFlags {
                            mirror_x: horizontal,
                            mirror_y: vertical,
                        }
                    };
                    let sx = sign_extend(x);
                    let sy = sign_extend(y);
                    let sw = if scaled { sign_extend(p4) } else { 0 };
                    let sh = if scaled { sign_extend(p5) } else { 0 };
                    if scaled {
                        host.blit_frame_scaled(entry.frame, sx, sy, sw, sh, flags);
                    } else {
                        host.blit_frame(entry.frame, sx, sy, flags);
                    }
                    let dw = if scaled {
                        sw
                    } else {
                        i32::from(entry.frame.width)
                    };
                    let dh = if scaled {
                        sh
                    } else {
                        i32::from(entry.frame.height) + 2
                    };
                    if sx < state.canvas_width
                        && sy < state.canvas_height
                        && sx.wrapping_add(dw) > 0
                        && sy.wrapping_add(dh) > 0
                    {
                        state.drawn_draws.push(SpriteDraw {
                            slot: p3,
                            frame: p2,
                            x: sx,
                            y: sy,
                            scaled,
                            w: sw,
                            h: sh,
                            flags,
                        });
                    }
                }
            }
        }
        0xA601 => {}
        0xA704 => {
            if state.active_file.is_some() {
                host.refresh_file();
            }
        }
        0xAF02 => {}
        0xAF1F | 0xAF2F => {}
        _ => {
            if (0xA014..=0xA094).contains(&opcode) || opcode == 0xA0B5 {
                if idle {
                    return;
                }
                let rx = sign_extend(x);
                let ry = sign_extend(y);
                let rw = sign_extend(p2);
                let rh = sign_extend(p3);
                if rw <= 0
                    || rh <= 0
                    || rx + rw > state.canvas_width
                    || ry + rh > state.canvas_height
                {
                    return;
                }
                a_range_family1(opcode, rx, ry, rw, rh, p4, object, host);
            } else if (0xA204..=0xA294).contains(&opcode) {
                a_range_family2(opcode, sign_extend(x), sign_extend(y), state, host);
            }
        }
    }
    let _ = (node, p6);
}

#[allow(clippy::too_many_arguments)]
fn a_range_family1(
    opcode: u16,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    _p4: u16,
    object: &mut TtmObject,
    host: &mut dyn TtmHost,
) {
    let rect = Rect::new(x, y, w, h);
    match opcode {
        0xA014 => {}
        0xA024 => {
            if w >= 3 && h >= 3 {
                present_fill_rect(host, rect);
            }
        }
        0xA034 => {
            let r = (w / 2).max(h / 2);
            if r > 0 {
                let half_w = w / 2;
                let half_h = h / 2;
                for di in (0..r).rev() {
                    let p_w = 1000 * half_w / r;
                    let p_h = 1000 * half_h / r;
                    let off_w = p_w * di / 1000;
                    let off_h = p_h * di / 1000;
                    let inner =
                        Rect::new(x + half_w - off_w, y + half_h - off_h, off_w * 2, off_h * 2);
                    let top = Rect::new(x, y, w, inner.y - y);
                    let bottom = Rect::new(x, inner.bottom(), w, y + h - inner.bottom());
                    let left = Rect::new(x, inner.y, inner.x - x, inner.h);
                    let right = Rect::new(inner.right(), inner.y, x + w - inner.right(), inner.h);
                    present_fill_rect(host, top);
                    present_fill_rect(host, bottom);
                    present_fill_rect(host, left);
                    present_fill_rect(host, right);
                }
            }
        }
        0xA044 => {
            for pass in 1..=10 {
                let mut row = y + pass;
                while row <= y + h {
                    present_fill_rect(host, Rect::new(x, row, w, 1));
                    row += 10;
                }
            }
        }
        0xA054 => {
            let pixels = host.capture_region(rect);
            if let Some(pixels) = pixels {
                object.capture(0, rect, pixels);
            } else {
                object.captures[0].rect = rect;
                object.captures[0].pixels = None;
            }
        }
        0xA064 => {
            if let Some(cell) = object.restore_capture(0) {
                if let Some(pixels) = &cell.pixels {
                    host.restore_region(cell.rect, pixels);
                    host.present_rect(cell.rect);
                }
            }
        }
        0xA074 => {
            let mut band = 0;
            while band <= h - 6 {
                present_fill_rect(host, Rect::new(x, band, w, 3));
                band += 1;
            }
        }
        0xA084 => {
            let mut start = y + h - 3;
            while start >= y + 3 {
                present_fill_rect(host, Rect::new(x, start, w, 3));
                start -= 1;
            }
        }
        0xA094 => {
            let r = (w / 2).max(h / 2);
            for di in 1..=r {
                let half_w = w / 2;
                let half_h = h / 2;
                let p_w = 1000 * half_w / r;
                let p_h = 1000 * half_h / r;
                let off_w = p_w * di / 1000;
                let off_h = p_h * di / 1000;
                present_fill_rect(
                    host,
                    Rect::new(x + half_w - off_w, y + half_h - off_h, off_w * 2, off_h * 2),
                );
            }
        }
        0xA0B5 => present_fill_rect(host, rect),
        _ => {
            let repeats = h - 5;
            for _ in 0..repeats.max(0) {
                present_fill_rect(host, Rect::new(x, y, w, 3));
            }
        }
    }
}

fn a_range_family2(opcode: u16, x: i32, y: i32, state: &TtmState, host: &mut dyn TtmHost) {
    let index = ((opcode - 0xA204) >> 4) as usize;
    let text = if index < TEXT_SLOTS {
        state.text_slots[index].as_slice()
    } else {
        &[]
    };
    host.draw_text(x, y, text, state.pen_fg, state.pen_bg);
    let width = text.len().saturating_mul(8) as i32;
    if width > 0 {
        host.present_rect(Rect::new(x, y, width, 15));
    }
}

#[allow(clippy::too_many_arguments)]
fn a_window_stage(
    opcode: u16,
    x: u16,
    y: u16,
    p2: u16,
    p3: u16,
    p4: u16,
    p5: u16,
    _p6: u16,
    object: &TtmObject,
    state: &TtmState,
    host: &mut dyn TtmHost,
) {
    let sx = sign_extend(x);
    let sy = sign_extend(y);
    match opcode {
        0xA002 => default_blit(host, state, sx, sy, 8, 1),
        0xA0A4 => {
            let x2 = sign_extend(p2);
            let y2 = sign_extend(p3);
            let left = sx.min(x2);
            let top = sy.min(y2);
            default_blit(
                host,
                state,
                left,
                top,
                (sx - x2).abs() + 8,
                (sy - y2).abs() + 2,
            );
        }
        0xA404 | 0xA424 => default_blit(
            host,
            state,
            sx.wrapping_sub(20),
            sy,
            sign_extend(p2).wrapping_add(48),
            sign_extend(p3).wrapping_add(1),
        ),
        0xA504 | 0xA506 | 0xA514 | 0xA516 | 0xA524 | 0xA526 | 0xA534 | 0xA536 => {
            if let Some(cell) = object.frame_slot(p3) {
                if (opcode & 0xF) == 6 {
                    if let Some(_frame) = cell.bitmap.frames.get(p2 as usize) {
                        default_blit(host, state, sx, sy, sign_extend(p4), sign_extend(p5));
                    }
                } else if let Some(frame) = cell.bitmap.frames.get(p2 as usize) {
                    default_blit(
                        host,
                        state,
                        sx,
                        sy,
                        frame.width as i32,
                        frame.height as i32 + 2,
                    );
                }
            }
        }
        0xA5A7 => default_blit(
            host,
            state,
            sx,
            sy,
            sign_extend(p4) - sx,
            sign_extend(p5) - sy,
        ),
        0xA601 => {
            if let Some(cell) = object.capture_slot(x) {
                if cell.is_present() {
                    default_blit(
                        host,
                        state,
                        cell.rect.x,
                        cell.rect.y,
                        cell.rect.w,
                        cell.rect.h,
                    );
                }
            }
        }
        0xA704 => {
            if state.active_file.is_some() {
                default_blit(host, state, sx, sy, sign_extend(p2), sign_extend(p3));
            }
        }
        0xAF02 => {}
        0xAF1F | 0xAF2F => default_blit(host, state, 0, 0, state.canvas_width, state.canvas_height),
        _ => default_blit(
            host,
            state,
            sx,
            sy,
            sign_extend(p2).wrapping_add(8),
            sign_extend(p3).wrapping_add(2),
        ),
    }
}

fn advance_page(node: &mut TtmNode, frame_counter: u32) -> bool {
    if node.interval != 0 {
        if frame_counter.wrapping_sub(node.deadline) >= 0x8000_0000 {
            return false;
        }
        node.deadline = frame_counter.wrapping_add(node.interval as u32);
    }
    node.idle_latch = false;
    if node.pending_page == -1 {
        node.current_page = node.current_page.saturating_add(1);
    } else {
        node.current_page = node.pending_page;
        node.pending_page = -1;
    }
    true
}

pub fn tick_node(
    object: &mut TtmObject,
    node: &mut TtmNode,
    state: &mut TtmState,
    host: &mut dyn TtmHost,
    rng: &mut Rng,
    frame_counter: u32,
) -> NodeTick {
    node.last_armed = -1;
    if node.node_type == 6 || !matches!(node.play_state, 1 | 2 | 3 | 5) {
        return NodeTick {
            ran: false,
            executed_page: None,
            finished: false,
            advanced: false,
            current_page: node.current_page,
        };
    }
    if node.held_draws.is_empty() && node.seed_draws.is_empty() && !object.held_draws.is_empty() {
        node.seed_draws = object.held_draws.clone();
        node.seed_versions = [0; FRAME_SLOTS];
        for draw in &node.seed_draws {
            if let Some(slot) = node.seed_versions.get_mut(draw.slot as usize) {
                *slot = object
                    .slot_versions
                    .get(draw.slot as usize)
                    .copied()
                    .unwrap_or(0);
            }
        }
    }
    state.reposition = false;
    state.interval = -1;
    state.drawn_draws.clear();
    state.pen_fg = node.pen_fg;
    state.pen_bg = node.pen_bg;
    if node.clip.enabled {
        host.set_clip(
            node.clip.left,
            node.clip.top,
            node.clip.right,
            node.clip.bottom,
        );
    } else {
        host.set_clip(
            0,
            0,
            state.canvas_width.saturating_sub(1),
            state.canvas_height.saturating_sub(1),
        );
    }
    let page_before = node.current_page;
    let finished = run_page_stream(object, node, state, host, rng, page_before);
    if !finished || node.node_type == 5 {
        state.drawn_draws.clear();
        if node.node_type != 5 {
            node.pending_page = node.base_page;
            node.play_state = 4;
        }
        if node.play_state == 3
            && node.retire_deadline != 0
            && node.retire_deadline <= frame_counter
        {
            node.play_state = 4;
        }
        return NodeTick {
            ran: true,
            executed_page: Some(page_before),
            finished,
            advanced: false,
            current_page: node.current_page,
        };
    }
    let replay_held = state.display_mode > 2 && !state.default_blit_suppressed;
    if !state.drawn_draws.is_empty() {
        let drawn = core::mem::take(&mut state.drawn_draws);
        let mut touched: Vec<u16> = Vec::new();
        for pose in &drawn {
            if !touched.contains(&pose.slot) {
                touched.push(pose.slot);
            }
        }
        object.held_draws.clear();
        for &slot in &touched {
            if let Some(version) = object.slot_versions.get_mut(slot as usize) {
                *version = version.wrapping_add(1);
            }
            for pose in &drawn {
                if pose.slot == slot && !object.held_draws.contains(pose) {
                    object.held_draws.push(*pose);
                }
            }
        }
        node.seed_draws.clear();
        let mut merged: Vec<SpriteDraw> = Vec::new();
        for pose in drawn {
            if !merged.contains(&pose) {
                merged.push(pose);
            }
        }
        node.held_draws = merged;
    } else {
        let seed_versions = node.seed_versions;
        node.seed_draws
            .retain(|old| seed_current(object, &seed_versions, old));
        if replay_held {
            replay_draws(host, state, object, &node.held_draws);
            replay_draws(host, state, object, &node.seed_draws);
        }
    }
    node.idle_latch = true;
    node.last_armed = node.current_page;
    if state.interval != -1 && state.interval != node.interval {
        node.interval = state.interval;
        node.deadline = frame_counter.wrapping_add(state.interval as u32);
    }
    let advanced;
    if !state.reposition {
        if state.lookup != -1 {
            node.pending_page = state.lookup;
            node.marker = state.lookup == node.current_page;
        }
        advanced = if node.play_state == 5 {
            false
        } else {
            advance_page(node, frame_counter)
        };
    } else {
        node.pending_page = node.base_page;
        match node.play_state {
            2 if node.countdown != 0 => {
                advanced = advance_page(node, frame_counter);
                if advanced {
                    node.countdown = node.countdown.saturating_sub(1);
                }
            }
            3 if node.retire_deadline != 0 => {
                advanced = advance_page(node, frame_counter);
            }
            _ => {
                advanced = advance_page(node, frame_counter);
                if advanced {
                    node.play_state = 4;
                    node.interval = 0;
                }
            }
        }
    }
    if node.play_state == 3 && node.retire_deadline != 0 && node.retire_deadline <= frame_counter {
        node.play_state = 4;
    }
    NodeTick {
        ran: true,
        executed_page: Some(page_before),
        finished: true,
        advanced,
        current_page: node.current_page,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::host::AssetSource;
    use crate::palette;
    use crate::resource;
    use crate::scene;
    use crate::visual;
    use alloc::vec;
    use antics_assets::archive::Archive;
    use antics_assets::bmp::Frame;
    use antics_assets::ttm::TtmRecord;

    fn archive() -> Archive {
        let map = crate::corpus::read("RESOURCE.MAP");
        let data = crate::corpus::read("RESOURCE.001");
        Archive::parse(&map, &data).unwrap()
    }

    fn fishwalk() -> TtmObject {
        let archive = archive();
        let record = archive.get("FISHWALK.TTM").unwrap();
        TtmObject::parse(19, b"FISHWALK.TTM", &record.payload).unwrap()
    }

    fn record_words(opcode: u16, words: &[u16]) -> TtmRecord {
        let mut payload = Vec::new();
        for word in words {
            payload.extend_from_slice(&word.to_le_bytes());
        }
        TtmRecord::Words { opcode, payload }
    }

    fn page(records: Vec<TtmRecord>) -> TtmPage {
        TtmPage { records }
    }

    #[derive(Default)]
    struct TraceHost {
        backdrops: Vec<Vec<u8>>,
        bitmaps: Vec<Vec<u8>>,
        palettes: Vec<Vec<u8>>,
        frames: Vec<(i32, i32, bool, bool)>,
        presents: Vec<Rect>,
        sounds: Vec<u16>,
        ellipses: Vec<(i32, i32, i32, bool)>,
        copies: Vec<(Rect, Layer, Layer)>,
        published: Vec<Palette>,
        clips: Vec<(i32, i32, i32, i32)>,
    }

    impl TtmHost for TraceHost {
        fn load_backdrop(&mut self, name: &[u8]) -> bool {
            self.backdrops.push(name.to_vec());
            true
        }

        fn load_bitmap(&mut self, name: &[u8]) -> Option<BitmapSet> {
            self.bitmaps.push(name.to_vec());
            Some(BitmapSet {
                frames: vec![
                    Frame {
                        width: 4,
                        height: 2,
                        pixels: vec![0; 8],
                    };
                    8
                ],
                overlay: None,
            })
        }

        fn capture_region(&mut self, rect: Rect) -> Option<Vec<u8>> {
            Some(vec![3; (rect.w * rect.h) as usize])
        }

        fn load_palette(&mut self, name: &[u8]) -> Option<Palette> {
            self.palettes.push(name.to_vec());
            Some(palette::ZERO)
        }

        fn publish_palette(&mut self, palette: Palette) {
            self.published.push(palette);
        }

        fn play_sound(&mut self, id: u16) {
            self.sounds.push(id);
        }

        fn present_rect(&mut self, rect: Rect) {
            self.presents.push(rect);
        }

        fn copy_layers(&mut self, rect: Rect, source: Layer, dest: Layer) {
            self.copies.push((rect, source, dest));
        }

        fn draw_ellipse(
            &mut self,
            cx: i32,
            cy: i32,
            radius: i32,
            _color: u8,
            filled: bool,
            _fill_color: u8,
        ) {
            self.ellipses.push((cx, cy, radius, filled));
        }

        fn blit_frame(&mut self, frame: &Frame, x: i32, y: i32, flags: BlitFlags) -> Option<Rect> {
            self.frames.push((x, y, flags.mirror_x, flags.mirror_y));
            let _ = frame;
            None
        }

        fn set_clip(&mut self, left: i32, top: i32, right: i32, bottom: i32) {
            self.clips.push((left, top, right, bottom));
        }
    }

    #[test]
    fn registry_builds_page_table_spawn_lookup_and_frame_table() {
        let object = fishwalk();
        assert_eq!(object.page_count, 23);
        assert_eq!(object.lookup(19), 1);
        assert_eq!(object.lookup(0xFFFF), -1);
        assert_eq!(object.spawns().len(), 1);
        assert_eq!(
            object.spawns()[0],
            SpriteRegistration {
                key: 19,
                id: 19,
                page: 1,
            }
        );
        assert!(object.page_records(0).is_some());
        assert!(object.page_records(22).is_some());
        assert!(object.page_records(23).is_none());

        let pages = vec![
            Some(page(vec![record_words(0x1101, &[7])])),
            None,
            Some(page(vec![record_words(0x1111, &[7])])),
        ];
        let mut synthetic = TtmObject::from_pages(5, b"SYN.TTM", 3, pages);
        assert_eq!(synthetic.lookup(7), 0);
        assert_eq!(synthetic.lookup(8), -1);
        assert_eq!(synthetic.spawns().len(), 1);
        assert_eq!(synthetic.spawns()[0].page, 2);

        let bitmap = BitmapSet {
            frames: vec![Frame {
                width: 2,
                height: 2,
                pixels: vec![0, 1, 2, 0],
            }],
            overlay: None,
        };
        assert!(synthetic.load_bitmap_slot(2, b"TEST.BMP".to_vec(), bitmap));
        assert!(synthetic.frame(2, 0).is_some());
        assert!(!synthetic.frame(2, 1).is_some());
        assert!(synthetic.frame(8, 0).is_none());
        assert!(synthetic.free_bitmap_slot(2));
        assert!(synthetic.frame(2, 0).is_none());
    }

    #[test]
    fn shipped_writer_bind_quirks_still_register_sprites() {
        let archive = archive();
        for (name, key, expected) in [
            ("MJJOG.TTM", 3, &[17u16][..]),
            ("MJSAND.TTM", 1, &[13u16, 17][..]),
            ("GJGULIVR.TTM", 2, &[4u16, 17, 68][..]),
        ] {
            let record = archive.get(name).unwrap();
            let object = TtmObject::parse(key, name.as_bytes(), &record.payload).unwrap();
            let ids: Vec<u16> = object.spawns().iter().map(|spawn| spawn.id).collect();
            for &id in expected {
                assert!(ids.contains(&id), "{name} spawns {id}: {ids:?}");
            }
        }
    }

    #[test]
    fn fishwalk_pages_advance_after_the_wait_deadline() {
        let object = fishwalk();
        let mut registry = ObjectRegistry::new();
        registry.push(object);
        let mut node = TtmNode::new(19, 19, 0);
        let mut state = TtmState::new();
        let mut host = TraceHost::default();
        let mut rng = Rng::new();

        let first = registry.tick_node(&mut node, &mut state, &mut host, &mut rng, 0);
        assert!(first.ran && first.finished && first.advanced);
        assert_eq!(first.executed_page, Some(0));
        assert_eq!(first.current_page, 1);
        assert_eq!(host.palettes, vec![b"JOHNCAST.PAL".to_vec()]);
        assert_eq!(host.backdrops, vec![b"ISLETEMP.SCR".to_vec()]);

        let second = registry.tick_node(&mut node, &mut state, &mut host, &mut rng, 1);
        assert!(second.ran && second.finished && !second.advanced);
        assert_eq!(second.executed_page, Some(1));
        assert_eq!(second.current_page, 1);
        assert_eq!(
            host.bitmaps,
            vec![
                b"TRUNK.BMP".to_vec(),
                b"MJFISH1.BMP".to_vec(),
                b"JOHNWALK.BMP".to_vec()
            ]
        );
        assert_eq!(host.frames, vec![(400, 213, false, false)]);
        assert_eq!(node.interval, 8);

        for frame in 2..9 {
            let tick = registry.tick_node(&mut node, &mut state, &mut host, &mut rng, frame);
            assert!(tick.ran && tick.finished && !tick.advanced);
            assert_eq!(tick.executed_page, Some(1));
            assert_eq!(tick.current_page, 1);
        }
        assert_eq!(host.bitmaps.len(), 3);

        let ninth = registry.tick_node(&mut node, &mut state, &mut host, &mut rng, 9);
        assert!(ninth.ran && ninth.finished && ninth.advanced);
        assert_eq!(ninth.executed_page, Some(1));
        assert_eq!(ninth.current_page, 2);
        assert!(!node.idle_latch);

        let third = registry.tick_node(&mut node, &mut state, &mut host, &mut rng, 10);
        assert!(third.ran && third.finished);
        assert_eq!(third.executed_page, Some(2));
        assert_eq!(host.frames.last(), Some(&(406, 214, false, false)));
        assert_eq!(host.bitmaps.len(), 3);
    }

    #[test]
    fn advance_deadline_survives_the_frame_counter_wrap() {
        let mut node = TtmNode::new(0, 0, 0);
        node.interval = 10;
        node.deadline = 5;
        node.current_page = 0;

        assert!(!advance_page(&mut node, 0xFFFF_FFF0));
        assert_eq!(node.current_page, 0);

        assert!(advance_page(&mut node, 5));
        assert_eq!(node.current_page, 1);
        assert_eq!(node.deadline, 15);
    }

    #[test]
    fn capture_slots_store_lookup_and_restore_rectangles() {
        let pages = vec![
            Some(page(vec![
                record_words(0x1121, &[0]),
                record_words(0xA054, &[10, 20, 30, 40]),
                record_words(0xA601, &[0]),
            ])),
            Some(page(vec![
                record_words(0xA064, &[10, 20, 30, 40]),
                record_words(0x00C0, &[]),
                record_words(0xA601, &[0]),
            ])),
        ];
        let mut object = TtmObject::from_pages(1, b"CAP.TTM", 2, pages);
        let mut node = TtmNode::new(1, 0, 0);
        node.idle_latch = false;
        let mut state = TtmState::new();
        let mut host = TraceHost::default();
        let mut rng = Rng::new();
        assert!(run_page_stream(
            &mut object,
            &mut node,
            &mut state,
            &mut host,
            &mut rng,
            0
        ));
        assert!(object.captures[0].is_present());
        assert_eq!(object.captures[0].rect, Rect::new(10, 20, 30, 40));
        assert_eq!(
            host.presents,
            vec![Rect::new(10, 20, 38, 42), Rect::new(10, 20, 30, 40)]
        );
        assert!(run_page_stream(
            &mut object,
            &mut node,
            &mut state,
            &mut host,
            &mut rng,
            1
        ));
        assert!(!object.captures[0].is_present());
        assert_eq!(host.presents.len(), 4);
    }

    #[test]
    fn capture_restore_uses_host_pixels() {
        struct CaptureHost {
            saved: Vec<u8>,
            restored: bool,
        }
        impl TtmHost for CaptureHost {
            fn capture_region(&mut self, rect: Rect) -> Option<Vec<u8>> {
                Some(vec![7; (rect.w * rect.h) as usize])
            }
            fn restore_region(&mut self, _rect: Rect, pixels: &[u8]) {
                self.saved = pixels.to_vec();
                self.restored = true;
            }
        }
        let pages = vec![Some(page(vec![
            record_words(0xA054, &[1, 2, 3, 4]),
            record_words(0xA064, &[1, 2, 3, 4]),
        ]))];
        let mut object = TtmObject::from_pages(1, b"CAP.TTM", 1, pages);
        let mut node = TtmNode::new(1, 0, 0);
        let mut state = TtmState::new();
        let mut host = CaptureHost {
            saved: Vec::new(),
            restored: false,
        };
        let mut rng = Rng::new();
        run_page_stream(&mut object, &mut node, &mut state, &mut host, &mut rng, 0);
        assert!(host.restored);
        assert_eq!(host.saved, vec![7; 12]);
    }

    #[test]
    fn gates_offset_coordinates_and_reposition_publishes_pending() {
        let pages = vec![
            Some(page(vec![
                record_words(0x1101, &[5]),
                record_words(0x1021, &[0]),
            ])),
            Some(page(vec![record_words(0x0110, &[])])),
        ];
        let mut object = TtmObject::from_pages(1, b"P.TTM", 2, pages);
        let mut node = TtmNode::with_state(1, 5, 0, 1, 0);
        let mut state = TtmState::new();
        let mut host = TraceHost::default();
        let mut rng = Rng::new();
        let tick = tick_node(&mut object, &mut node, &mut state, &mut host, &mut rng, 0);
        assert!(tick.advanced);
        assert_eq!(node.current_page, 1);
        assert_eq!(node.play_state, 1);
        let tick = tick_node(&mut object, &mut node, &mut state, &mut host, &mut rng, 1);
        assert!(tick.finished);
        assert!(tick.advanced);
        assert_eq!(node.current_page, 0);
        assert_eq!(node.play_state, 4);
        assert_eq!(node.interval, 0);
    }

    #[test]
    fn wait_page_replays_the_last_drawn_sprite_pose() {
        let pages = vec![
            Some(page(vec![
                record_words(0xA504, &[10, 20, 0, 3]),
                record_words(0x1021, &[0]),
            ])),
            Some(page(vec![
                record_words(0xA601, &[0]),
                record_words(0x1021, &[0]),
            ])),
            Some(page(vec![record_words(0x1021, &[0])])),
        ];
        let mut object = TtmObject::from_pages(1, b"HOLD.TTM", 3, pages);
        assert!(object.load_bitmap_slot(
            3,
            b"HOLD.BMP".to_vec(),
            BitmapSet {
                frames: vec![Frame {
                    width: 4,
                    height: 2,
                    pixels: vec![0; 8],
                }],
                overlay: None,
            }
        ));
        let mut node = TtmNode::new(1, 0, 0);
        let mut state = TtmState::new();
        let mut host = TraceHost::default();
        let mut rng = Rng::new();

        let first = tick_node(&mut object, &mut node, &mut state, &mut host, &mut rng, 0);
        assert!(first.finished);
        assert_eq!(host.frames.len(), 1);
        assert_eq!(host.presents, vec![Rect::new(10, 20, 4, 4)]);
        assert_eq!(object.held_draws.len(), 1);
        assert_eq!(node.current_page, 1);

        let wait = tick_node(&mut object, &mut node, &mut state, &mut host, &mut rng, 1);
        assert!(wait.finished);
        assert_eq!(host.frames.len(), 2);
        assert_eq!(host.frames[1], (10, 20, false, false));
        assert_eq!(host.presents.len(), 2);
        assert_eq!(host.presents[1], Rect::new(10, 20, 4, 4));
        assert_eq!(node.current_page, 2);

        let bare = tick_node(&mut object, &mut node, &mut state, &mut host, &mut rng, 2);
        assert!(bare.finished);
        assert_eq!(host.frames.len(), 3);
        assert_eq!(node.current_page, 3);

        let done = tick_node(&mut object, &mut node, &mut state, &mut host, &mut rng, 3);
        assert!(!done.finished);
        assert_eq!(node.play_state, 4);
        assert_eq!(host.frames.len(), 3);

        let idle = tick_node(&mut object, &mut node, &mut state, &mut host, &mut rng, 4);
        assert!(!idle.ran);
        assert_eq!(host.frames.len(), 3);
        assert_eq!(object.held_draws.len(), 1);
    }

    #[test]
    fn new_page_drops_poses_from_slots_it_no_longer_draws() {
        let pages = vec![
            Some(page(vec![
                record_words(0xA504, &[10, 20, 0, 1]),
                record_words(0xA504, &[30, 40, 0, 3]),
                record_words(0x1021, &[0]),
            ])),
            Some(page(vec![
                record_words(0xA504, &[50, 60, 0, 3]),
                record_words(0x1021, &[0]),
            ])),
            Some(page(vec![record_words(0x1021, &[0])])),
        ];
        let mut object = TtmObject::from_pages(1, b"POSE.TTM", 3, pages);
        for slot in [1, 3] {
            assert!(object.load_bitmap_slot(
                slot,
                Vec::new(),
                BitmapSet {
                    frames: vec![Frame {
                        width: 4,
                        height: 2,
                        pixels: vec![0; 8]
                    }],
                    overlay: None,
                }
            ));
        }
        let mut node = TtmNode::new(1, 0, 0);
        let mut state = TtmState::new();
        let mut host = TraceHost::default();
        let mut rng = Rng::new();
        tick_node(&mut object, &mut node, &mut state, &mut host, &mut rng, 0);
        assert_eq!(node.held_draws.len(), 2);
        tick_node(&mut object, &mut node, &mut state, &mut host, &mut rng, 1);
        assert_eq!(node.held_draws.len(), 1);
        assert_eq!(node.held_draws[0].slot, 3);
        let before = host.frames.len();
        tick_node(&mut object, &mut node, &mut state, &mut host, &mut rng, 2);
        assert_eq!(host.frames[before..], [(50, 60, false, false)]);
    }

    #[test]
    fn legacy_page_leading_bind_registers_a_spawn_but_not_a_lookup() {
        let pages = vec![
            Some(page(vec![record_words(0x1183, &[0x000c, 0x0000, 0x0000])])),
            Some(page(vec![record_words(0x1201, &[0x0011])])),
        ];
        let object = TtmObject::from_pages(1, b"LEGACY.TTM", 2, pages);
        assert_eq!(object.spawns().len(), 1);
        assert_eq!(object.spawns()[0].id, 0x11);
        assert_eq!(object.lookup(0x11), -1);
    }

    #[test]
    fn concurrent_nodes_keep_their_own_held_pose() {
        let pages = vec![
            Some(page(vec![
                record_words(0xA504, &[10, 20, 0, 3]),
                record_words(0x1021, &[0]),
            ])),
            Some(page(vec![
                record_words(0xA504, &[30, 40, 0, 3]),
                record_words(0x1021, &[0]),
            ])),
            Some(page(vec![
                record_words(0xA601, &[0]),
                record_words(0x1021, &[0]),
            ])),
        ];
        let mut object = TtmObject::from_pages(1, b"HOLD.TTM", 3, pages);
        assert!(object.load_bitmap_slot(
            3,
            b"HOLD.BMP".to_vec(),
            BitmapSet {
                frames: vec![Frame {
                    width: 4,
                    height: 2,
                    pixels: vec![0; 8],
                }],
                overlay: None,
            }
        ));
        let mut state = TtmState::new();
        let mut host = TraceHost::default();
        let mut rng = Rng::new();

        let mut node_a = TtmNode::new(1, 0, 0);
        let mut node_b = TtmNode::new(1, 1, 1);
        tick_node(&mut object, &mut node_a, &mut state, &mut host, &mut rng, 0);
        tick_node(&mut object, &mut node_b, &mut state, &mut host, &mut rng, 1);
        assert_eq!(node_a.held_draws[0].x, 10);
        assert_eq!(node_b.held_draws[0].x, 30);

        node_a.current_page = 2;
        node_b.current_page = 2;
        tick_node(&mut object, &mut node_a, &mut state, &mut host, &mut rng, 2);
        assert_eq!(host.frames.last(), Some(&(10, 20, false, false)));
        tick_node(&mut object, &mut node_b, &mut state, &mut host, &mut rng, 3);
        assert_eq!(host.frames.last(), Some(&(30, 40, false, false)));

        let mut node_c = TtmNode::new(1, 2, 2);
        tick_node(&mut object, &mut node_c, &mut state, &mut host, &mut rng, 4);
        assert_eq!(host.frames.last(), Some(&(30, 40, false, false)));
    }

    #[test]
    fn new_frame_replaces_inherited_pose_even_across_slots() {
        let pages = vec![
            Some(page(vec![
                record_words(0xA504, &[10, 20, 0, 3]),
                record_words(0x1021, &[5]),
            ])),
            Some(page(vec![
                record_words(0xA504, &[30, 40, 1, 3]),
                record_words(0x1021, &[5]),
            ])),
            Some(page(vec![
                record_words(0xA504, &[50, 60, 0, 2]),
                record_words(0x1021, &[5]),
            ])),
            Some(page(vec![
                record_words(0xA601, &[0]),
                record_words(0x1021, &[5]),
            ])),
        ];
        let mut object = TtmObject::from_pages(1, b"SEED.TTM", 4, pages);
        assert!(object.load_bitmap_slot(
            3,
            b"SLOT3.BMP".to_vec(),
            BitmapSet {
                frames: vec![
                    Frame {
                        width: 4,
                        height: 2,
                        pixels: vec![0; 8],
                    };
                    2
                ],
                overlay: None,
            }
        ));
        assert!(object.load_bitmap_slot(
            2,
            b"SLOT2.BMP".to_vec(),
            BitmapSet {
                frames: vec![Frame {
                    width: 4,
                    height: 2,
                    pixels: vec![0; 8],
                }],
                overlay: None,
            }
        ));
        let mut state = TtmState::new();
        let mut host = TraceHost::default();
        let mut rng = Rng::new();

        let mut node_a = TtmNode::with_state(1, 1, 0, 1, 0);
        let mut node_b = TtmNode::with_state(1, 2, 2, 1, 0);
        tick_node(&mut object, &mut node_a, &mut state, &mut host, &mut rng, 0);
        assert_eq!(node_a.held_draws.len(), 1);

        tick_node(&mut object, &mut node_b, &mut state, &mut host, &mut rng, 0);
        assert_eq!(node_b.held_draws.len(), 1);
        assert_eq!(node_b.held_draws[0].slot, 2);
        assert!(node_b.seed_draws.is_empty());

        node_a.current_page = 1;
        tick_node(&mut object, &mut node_a, &mut state, &mut host, &mut rng, 0);
        assert_eq!(node_a.held_draws.len(), 1);
        assert_eq!(node_a.held_draws[0].x, 30);

        let before = host.frames.len();
        tick_node(&mut object, &mut node_b, &mut state, &mut host, &mut rng, 0);
        assert!(node_b.seed_draws.is_empty());
        assert_eq!(host.frames[before..], [(50, 60, false, false)]);

        let held_slots: Vec<u16> = object.held_draws.iter().map(|draw| draw.slot).collect();
        assert_eq!(held_slots, [2]);
        assert!(object
            .held_draws
            .iter()
            .any(|draw| draw.slot == 2 && draw.x == 50));
    }

    #[test]
    fn pen_and_clip_globals_reload_per_node_before_the_stream() {
        let pages = vec![
            Some(page(vec![
                record_words(0x2002, &[9, 8]),
                record_words(0x4004, &[304, 303, 324, 317]),
            ])),
            Some(page(vec![record_words(0x1021, &[0])])),
        ];
        let mut object = TtmObject::from_pages(1, b"CLIP.TTM", 2, pages);
        let mut state = TtmState::new();
        let mut host = TraceHost::default();
        let mut rng = Rng::new();

        let mut first = TtmNode::new(1, 0, 0);
        tick_node(&mut object, &mut first, &mut state, &mut host, &mut rng, 0);
        assert_eq!(state.pen_fg, 9);
        assert_eq!(host.clips.last(), Some(&(304, 303, 324, 317)));

        let mut second = TtmNode::new(1, 0, 1);
        second.pen_fg = 7;
        tick_node(&mut object, &mut second, &mut state, &mut host, &mut rng, 1);
        assert_eq!(state.pen_fg, 7);
        assert_eq!(host.clips.last(), Some(&(0, 0, 639, 479)));
    }

    #[test]
    fn state_three_nodes_retire_only_on_a_live_deadline() {
        let pages = vec![Some(page(vec![]))];
        let mut object = TtmObject::from_pages(1, b"R.TTM", 1, pages);
        let mut state = TtmState::new();
        let mut host = TraceHost::default();
        let mut rng = Rng::new();

        // A zero retire deadline is the "no live deadline" sentinel: the node
        // keeps state 3 and follows the default advance path instead.
        let mut node = TtmNode::new(1, 1, 0);
        node.play_state = 3;
        let tick = tick_node(&mut object, &mut node, &mut state, &mut host, &mut rng, 9);
        assert!(tick.ran && tick.finished && tick.advanced);
        assert_eq!(node.current_page, 1);
        assert_eq!(node.play_state, 3);

        let mut node = TtmNode::new(1, 1, 0);
        node.play_state = 3;
        node.retire_deadline = 5;
        let tick = tick_node(&mut object, &mut node, &mut state, &mut host, &mut rng, 5);
        assert!(tick.finished);
        assert_eq!(node.play_state, 4);

        // Type-5 nodes whose page never resolves reach the same sentinel rule.
        let mut node = TtmNode::with_state(1, 1, 9, 3, 5);
        let tick = tick_node(&mut object, &mut node, &mut state, &mut host, &mut rng, 9);
        assert!(tick.ran && !tick.finished);
        assert_eq!(node.play_state, 3);

        let mut node = TtmNode::with_state(1, 1, 9, 3, 5);
        node.retire_deadline = 5;
        let tick = tick_node(&mut object, &mut node, &mut state, &mut host, &mut rng, 9);
        assert!(tick.ran && !tick.finished);
        assert_eq!(node.play_state, 4);
    }

    #[test]
    fn lookup_override_is_consumed_on_advance() {
        let pages = vec![
            Some(page(vec![
                record_words(0x1101, &[1]),
                record_words(0x1201, &[3]),
                record_words(0x1021, &[5]),
            ])),
            Some(page(vec![record_words(0x1101, &[2])])),
            Some(page(vec![record_words(0x1101, &[3])])),
        ];
        let mut object = TtmObject::from_pages(1, b"L.TTM", 3, pages);
        let mut node = TtmNode::new(1, 1, 0);
        let mut state = TtmState::new();
        let mut host = TraceHost::default();
        let mut rng = Rng::new();
        let first = tick_node(&mut object, &mut node, &mut state, &mut host, &mut rng, 0);
        assert!(first.finished && !first.advanced);
        assert_eq!(node.pending_page, 2);
        let later = tick_node(&mut object, &mut node, &mut state, &mut host, &mut rng, 5);
        assert!(later.advanced);
        assert_eq!(node.current_page, 2);
        assert_eq!(node.pending_page, -1);
    }

    #[test]
    fn f1xx_sets_text_slots_and_clears_higher_slots() {
        let pages = vec![Some(page(vec![
            TtmRecord::String {
                opcode: 0xF12F,
                text: b"hello".to_vec(),
            },
            TtmRecord::String {
                opcode: 0xF10F,
                text: b"first".to_vec(),
            },
        ]))];
        let mut object = TtmObject::from_pages(1, b"T.TTM", 1, pages);
        let mut node = TtmNode::new(1, 0, 0);
        let mut state = TtmState::new();
        let mut host = TraceHost::default();
        let mut rng = Rng::new();
        run_page_stream(&mut object, &mut node, &mut state, &mut host, &mut rng, 0);
        assert_eq!(state.text_slot(0), b"first");
        assert_eq!(state.text_slot(2), b"");
        assert!(state.text_slot(1).is_empty());
    }

    #[test]
    fn a404_and_a424_both_draw_filled_ellipses() {
        let pages = vec![Some(page(vec![
            record_words(0xA404, &[10, 20, 30, 40]),
            record_words(0xA424, &[50, 60, 30, 40]),
        ]))];
        let mut object = TtmObject::from_pages(1, b"E.TTM", 1, pages);
        let mut node = TtmNode::new(1, 1, 0);
        let mut state = TtmState::new();
        let mut host = TraceHost::default();
        let mut rng = Rng::new();
        run_page_stream(&mut object, &mut node, &mut state, &mut host, &mut rng, 0);
        assert_eq!(host.ellipses, vec![(30, 40, 20, true), (70, 80, 20, true)]);
    }

    #[test]
    fn b606_copies_the_rectangle_and_presents_it() {
        let pages = vec![Some(page(vec![
            record_words(0xB606, &[5, 6, 20, 10, 0, 1]),
            record_words(0xB606, &[7, 8, 4, 4, 1, 1]),
        ]))];
        let mut object = TtmObject::from_pages(1, b"B.TTM", 1, pages);
        let mut node = TtmNode::new(1, 1, 0);
        let mut state = TtmState::new();
        let mut host = TraceHost::default();
        let mut rng = Rng::new();
        run_page_stream(&mut object, &mut node, &mut state, &mut host, &mut rng, 0);
        assert_eq!(
            host.copies,
            vec![(Rect::new(5, 6, 20, 10), Layer::Compose, Layer::Shown)]
        );
        assert_eq!(host.presents, vec![Rect::new(5, 6, 20, 10)]);
    }

    #[test]
    fn family1_accepts_any_byte_value_in_the_range() {
        let pages = vec![Some(page(vec![record_words(0xA033, &[40, 50, 60, 8])]))];
        let mut object = TtmObject::from_pages(1, b"G.TTM", 1, pages);
        let mut node = TtmNode::new(1, 1, 0);
        let mut state = TtmState::new();
        let mut host = TraceHost::default();
        let mut rng = Rng::new();
        run_page_stream(&mut object, &mut node, &mut state, &mut host, &mut rng, 0);
        let band = Rect::new(40, 50, 60, 3);
        assert_eq!(
            host.presents,
            vec![band, band, band, Rect::new(40, 50, 68, 10)]
        );
    }

    #[test]
    fn family1_gate_tests_only_the_far_edges() {
        let pages = vec![Some(page(vec![record_words(
            0xA024,
            &[65526, 10, 100, 50],
        )]))];
        let mut object = TtmObject::from_pages(1, b"G.TTM", 1, pages);
        let mut node = TtmNode::new(1, 1, 0);
        let mut state = TtmState::new();
        let mut host = TraceHost::default();
        let mut rng = Rng::new();
        run_page_stream(&mut object, &mut node, &mut state, &mut host, &mut rng, 0);
        assert_eq!(
            host.presents,
            vec![Rect::new(-10, 10, 100, 50), Rect::new(-10, 10, 108, 52)]
        );
    }

    #[test]
    fn refresh_republishes_the_active_palette_across_objects() {
        let pages_a = vec![Some(page(vec![
            record_words(0x1061, &[0]),
            TtmRecord::String {
                opcode: 0xF05F,
                text: b"P1.PAL".to_vec(),
            },
        ]))];
        let pages_b = vec![Some(page(vec![record_words(0x4114, &[])]))];
        let mut object_a = TtmObject::from_pages(1, b"A.TTM", 1, pages_a);
        let mut object_b = TtmObject::from_pages(2, b"B.TTM", 1, pages_b);
        let mut node_a = TtmNode::new(1, 1, 0);
        let mut node_b = TtmNode::new(2, 2, 0);
        let mut state = TtmState::new();
        let mut host = TraceHost::default();
        let mut rng = Rng::new();

        run_page_stream(
            &mut object_a,
            &mut node_a,
            &mut state,
            &mut host,
            &mut rng,
            0,
        );
        assert_eq!(host.published.len(), 1);
        assert_eq!(state.published_palette.as_ref().map(|e| e.key), Some(1));

        run_page_stream(
            &mut object_b,
            &mut node_b,
            &mut state,
            &mut host,
            &mut rng,
            0,
        );
        assert_eq!(host.published.len(), 2);
        assert_eq!(host.published[1], palette::ZERO);
    }

    #[test]
    fn f04f_stores_the_resource_cell_without_loading_a_palette() {
        let pages = vec![
            Some(page(vec![TtmRecord::String {
                opcode: 0xF04F,
                text: b"X.PAL".to_vec(),
            }])),
            Some(page(vec![record_words(0x0090, &[])])),
        ];
        let mut object = TtmObject::from_pages(1, b"F.TTM", 2, pages);
        let mut node = TtmNode::new(1, 1, 0);
        let mut state = TtmState::new();
        let mut host = TraceHost::default();
        let mut rng = Rng::new();

        run_page_stream(&mut object, &mut node, &mut state, &mut host, &mut rng, 0);
        assert!(object.resource_cell(node.resource_select));
        assert!(host.palettes.is_empty());
        assert!(host.published.is_empty());

        run_page_stream(&mut object, &mut node, &mut state, &mut host, &mut rng, 1);
        assert!(!object.resource_cell(node.resource_select));
    }

    #[test]
    fn self_referencing_spawn_cycle_stops_at_the_depth_budget() {
        let pages = vec![Some(page(vec![
            record_words(0x1101, &[7]),
            record_words(0xC051, &[1]),
            record_words(0x3003, &[0, 0, 7]),
        ]))];
        let mut object = TtmObject::from_pages(1, b"CYCLE.TTM", 1, pages);
        let mut node = TtmNode::new(1, 0, 0);
        let mut state = TtmState::new();
        let mut host = TraceHost::default();
        let mut rng = Rng::new();
        assert_eq!(object.lookup(7), 0);
        assert!(run_page_stream(
            &mut object,
            &mut node,
            &mut state,
            &mut host,
            &mut rng,
            0
        ));
        assert_eq!(host.sounds, vec![1; MAX_RUN_DEPTH as usize + 1]);
        assert_eq!(state.nest_count, 0);
        assert_eq!(state.lookup, -1);
    }

    #[test]
    fn run_past_the_depth_budget_executes_nothing() {
        let pages = vec![Some(page(vec![record_words(0xC051, &[1])]))];
        let mut object = TtmObject::from_pages(1, b"DEEP.TTM", 1, pages);
        let mut node = TtmNode::new(1, 0, 0);
        let mut state = TtmState::new();
        let mut host = TraceHost::default();
        let mut rng = Rng::new();
        state.lookup = 42;
        let ran = run_page_stream_at(
            &mut object,
            &mut node,
            &mut state,
            &mut host,
            &mut rng,
            0,
            MAX_RUN_DEPTH + 1,
        );
        assert!(!ran);
        assert!(host.sounds.is_empty());
        assert!(host.presents.is_empty());
        assert_eq!(state.lookup, 42);
        assert_eq!(state.nest_count, 0);
    }

    struct ArchiveSource<'a>(&'a Archive);

    impl AssetSource for ArchiveSource<'_> {
        fn load(&self, name: &str) -> Option<&[u8]> {
            self.0.get(name).map(|record| record.payload.as_slice())
        }
    }

    struct CorpusHost<'a> {
        source: ArchiveSource<'a>,
        render: crate::render::Render,
        framebuffer: crate::framebuffer::Framebuffer,
        cache: resource::ResourceCache,
        sounds: crate::sound::SoundQueue,
        frames_drawn: usize,
    }

    impl<'a> CorpusHost<'a> {
        fn new(archive: &'a Archive) -> Self {
            let source = ArchiveSource(archive);
            let palette = resource::load_palette(&source, "JOHNCAST.PAL").unwrap();
            Self {
                source,
                render: crate::render::Render::new(640, 480),
                framebuffer: crate::framebuffer::Framebuffer::canvas(palette),
                cache: resource::ResourceCache::new(),
                sounds: crate::sound::SoundQueue::new(true),
                frames_drawn: 0,
            }
        }
    }

    impl TtmHost for CorpusHost<'_> {
        fn load_backdrop(&mut self, name: &[u8]) -> bool {
            let Ok(name) = core::str::from_utf8(name) else {
                return false;
            };
            let Ok(scr) = self.cache.scene(&self.source, name) else {
                return false;
            };
            scene::compose_backdrop(&mut self.render, &mut self.framebuffer, scr).is_ok()
        }

        fn load_bitmap(&mut self, name: &[u8]) -> Option<BitmapSet> {
            let Ok(name) = core::str::from_utf8(name) else {
                return None;
            };
            resource::load_bitmap(&self.source, name).ok()
        }

        fn load_palette(&mut self, name: &[u8]) -> Option<Palette> {
            let Ok(name) = core::str::from_utf8(name) else {
                return None;
            };
            resource::load_palette(&self.source, name).ok()
        }

        fn publish_palette(&mut self, palette: Palette) {
            self.framebuffer.palette = palette;
        }

        fn play_sound(&mut self, id: u16) {
            if id <= u8::MAX as u16 {
                self.sounds.play(id as u8);
            }
        }

        fn present_rect(&mut self, rect: Rect) {
            let _ = self.render.enqueue(
                crate::render::DrawOp {
                    rect,
                    source: crate::render::BufferId::Shown,
                    dest: crate::render::BufferId::Compose,
                    mode: crate::render::MODE_PRESENT,
                },
                0,
            );
            self.render
                .flush(&crate::render::DEFAULT_FLUSH_ORDER, &mut self.framebuffer);
        }

        fn blit_frame(&mut self, frame: &Frame, x: i32, y: i32, flags: BlitFlags) -> Option<Rect> {
            self.frames_drawn += 1;
            scene::compose_sprite(&mut self.render, &mut self.framebuffer, frame, x, y, flags)
                .ok()
                .flatten()
        }

        fn refresh_full(&mut self) {
            self.present_rect(Rect::new(0, 0, 640, 480));
        }
    }

    #[test]
    fn m4_ttm_visual_gate_renders_fishwalk_pages() {
        let archive = archive();
        let record = archive.get("FISHWALK.TTM").unwrap();
        let object = TtmObject::parse(19, b"FISHWALK.TTM", &record.payload).unwrap();
        let mut registry = ObjectRegistry::new();
        registry.push(object);
        let mut node = TtmNode::new(19, 19, 0);
        let mut state = TtmState::new();
        let mut host = CorpusHost::new(&archive);
        let mut rng = Rng::new();

        let first = registry.tick_node(&mut node, &mut state, &mut host, &mut rng, 0);
        assert!(first.finished && first.advanced);
        assert_eq!(first.current_page, 1);
        let second = registry.tick_node(&mut node, &mut state, &mut host, &mut rng, 1);
        assert!(second.finished && !second.advanced);
        assert_eq!(host.frames_drawn, 1);
        host.render
            .flush(&crate::render::DEFAULT_FLUSH_ORDER, &mut host.framebuffer);
        assert_eq!(host.framebuffer.palette[0], [168, 0, 168]);
        let mut used = [false; 16];
        for &pixel in &host.framebuffer.pixels {
            used[pixel as usize] = true;
        }
        assert!(used.iter().filter(|&&entry| entry).count() > 1);
        assert!(!host.framebuffer.dirty.is_empty());
        let image = visual::Image {
            width: 640,
            height: 480,
            pixels: &host.framebuffer.pixels,
            palette: &host.framebuffer.palette,
        };
        let path = visual::write_bmp("m4", "fishwalk-page2", &image).unwrap();
        assert_eq!(
            visual::read(&path).unwrap(),
            visual::encode_bmp(&image).unwrap()
        );
        visual::write_ppm("m4", "fishwalk-page2", &image).unwrap();
    }
}
