//! C ABI exported from the wasm module for the browser host.
//!
//! The host uploads the archive, initializes the runtime with the
//! current wall clock, then ticks with a monotonic millisecond clock.
//! Frame output, dirty rectangles and the execution status block are
//! read back through pointer exports; everything is a plain
//! `extern "C"` function and the module has zero imports.

use core::cell::UnsafeCell;
use core::slice;

use alloc_lib::boxed::Box;
use alloc_lib::string::String;
use alloc_lib::vec::Vec;
use antics_assets::archive::Archive;
use antics_assets::pal::Palette;
use antics_assets::scr::Scr;
use antics_assets::TABLES_RECORD;
use antics_runtime::director::Runtime;
use antics_runtime::error::Error as RuntimeError;
use antics_runtime::framebuffer::{CANVAS_HEIGHT, CANVAS_WIDTH};
use antics_runtime::host::{AssetSource, Clock, Date, Hm};
use antics_runtime::render::BufferId;
use antics_runtime::settings::Settings;
use antics_runtime::Rect;

use crate::alloc::{heap_alloc, heap_free};

const PAGE_SIZE: usize = 65_536;
const TICK_ERROR: u32 = 0x8000_0000;
const DEBUG_SLOTS: usize = 13;
const WAVE_SLOTS: usize = 25;
const SETTINGS_SLOTS: usize = 7;

pub const ERR_NOT_INIT: i32 = -1;
pub const ERR_INVALID_ARG: i32 = -2;
pub const ERR_NOT_FOUND: i32 = -3;
pub const ERR_FORMAT: i32 = -4;
pub const ERR_UNSUPPORTED: i32 = -5;

/// Everything the preview keeps alive between ABI calls.
struct PreviewState {
    archive: Archive,
    runtime: Runtime,
    date: Date,
    hm: Hm,
    waves: Vec<Vec<u8>>,
    default_tables: Option<Vec<u8>>,
    tables: Option<Vec<u8>>,
    dirty_staging: Vec<u16>,
    debug_staging: Vec<u32>,
    names_staging: Vec<u8>,
    settings_staging: [u32; SETTINGS_SLOTS],
}

/// Read-only view of the uploaded archive and waves for the runtime's
/// loaders; wave slots are indexed by sound id minus one.
struct PreviewSource<'a> {
    archive: &'a Archive,
    waves: &'a [Vec<u8>],
}

impl AssetSource for PreviewSource<'_> {
    fn load(&self, name: &str) -> Option<&[u8]> {
        self.archive
            .get(name)
            .map(|record| record.payload.as_slice())
    }

    fn list(&self) -> Vec<String> {
        self.archive
            .records
            .iter()
            .map(|record| record.name.clone())
            .collect()
    }

    fn wave(&self, id: u8) -> Option<&[u8]> {
        let slot = id.checked_sub(1)? as usize;
        let wave = self.waves.get(slot)?;
        if wave.is_empty() {
            None
        } else {
            Some(wave.as_slice())
        }
    }
}

/// Wall clock handed to the runtime per call: monotonic milliseconds for
/// the actor engine, calendar/time-of-day for rebuild seeds.
struct WallClock {
    now: u32,
    date: Date,
    hm: Hm,
}

impl Clock for WallClock {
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

fn runtime_code(error: RuntimeError) -> i32 {
    match error {
        RuntimeError::NotFound => ERR_NOT_FOUND,
        RuntimeError::Unsupported => ERR_UNSUPPORTED,
        _ => ERR_FORMAT,
    }
}

/// Single-threaded wasm global state; `UnsafeCell` avoids `static mut`
/// borrow rules while keeping the host-facing accessor simple.
struct SyncState(UnsafeCell<Option<Box<PreviewState>>>);

unsafe impl Sync for SyncState {}

static STATE: SyncState = SyncState(UnsafeCell::new(None));

/// Raw state slot (absent until the first archive upload).
fn state_slot() -> &'static mut Option<Box<PreviewState>> {
    unsafe { &mut *STATE.0.get() }
}

/// Live state, if initialized. The runtime lives on the heap so the
/// module's static data does not preallocate it.
fn state() -> Option<&'static mut PreviewState> {
    state_slot().as_deref_mut()
}

/// Borrow `len` bytes at a wasm linear-memory address supplied by JS.
/// The caller must keep the memory alive for the duration of the call.
unsafe fn input_bytes<'a>(pointer: u32, len: u32) -> Result<&'a [u8], i32> {
    if len == 0 {
        return Ok(&[]);
    }
    // Validate the guest pointer against the current linear-memory size so
    // a bad host pointer yields a clean error code instead of a trap.
    let end = pointer as u64 + len as u64;
    if pointer == 0 || end > memory_size_bytes() as u64 {
        return Err(ERR_INVALID_ARG);
    }
    Ok(slice::from_raw_parts(pointer as *const u8, len as usize))
}

fn memory_size_bytes() -> usize {
    core::arch::wasm32::memory_size(0) * PAGE_SIZE
}

/// Borrow a UTF-8 record name from wasm memory.
unsafe fn input_name<'a>(pointer: u32, len: u32) -> Result<&'a str, i32> {
    let bytes = input_bytes(pointer, len)?;
    core::str::from_utf8(bytes).map_err(|_| ERR_INVALID_ARG)
}

/// Drop all preview state and release its allocations.
#[no_mangle]
pub extern "C" fn antics_reset() {
    *state_slot() = None;
}

/// Parse `map`/`data`, install the archive, and construct the runtime.
/// Returns 0 on success or a negative error code.
#[no_mangle]
pub extern "C" fn antics_set_archive(
    map_ptr: u32,
    map_len: u32,
    data_ptr: u32,
    data_len: u32,
) -> i32 {
    let map = match unsafe { input_bytes(map_ptr, map_len) } {
        Ok(bytes) => bytes,
        Err(code) => return code,
    };
    let data = match unsafe { input_bytes(data_ptr, data_len) } {
        Ok(bytes) => bytes,
        Err(code) => return code,
    };
    let archive = match Archive::parse(map, data) {
        Ok(archive) => archive,
        Err(_) => return ERR_FORMAT,
    };
    let runtime = match Runtime::new(Settings::default()) {
        Ok(runtime) => runtime,
        Err(_) => return ERR_FORMAT,
    };
    *state_slot() = Some(Box::new(PreviewState {
        archive,
        runtime,
        date: Date::new(2000, 1, 1),
        hm: Hm::new(12, 0),
        waves: (0..WAVE_SLOTS).map(|_| Vec::new()).collect(),
        default_tables: None,
        tables: None,
        dirty_staging: Vec::new(),
        debug_staging: Vec::new(),
        names_staging: Vec::new(),
        settings_staging: [0; SETTINGS_SLOTS],
    }));
    0
}

/// Upload the default pack's content-table blob (`ATBL` container). The
/// shell serves it beside the module; overlays merge over this base.
/// Returns 0 on success or a negative error code.
#[no_mangle]
pub extern "C" fn antics_set_default_tables(ptr: u32, len: u32) -> i32 {
    let bytes = match unsafe { input_bytes(ptr, len) } {
        Ok(bytes) => bytes,
        Err(code) => return code,
    };
    let Some(state) = state() else {
        return ERR_NOT_INIT;
    };
    state.default_tables = Some(bytes.to_vec());
    0
}

/// Upload an explicit content-table blob (`ATBL` container). It takes
/// precedence over the archive's `TABLES.ATBL` record. Returns 0 on
/// success or a negative error code.
#[no_mangle]
pub extern "C" fn antics_set_tables(ptr: u32, len: u32) -> i32 {
    let bytes = match unsafe { input_bytes(ptr, len) } {
        Ok(bytes) => bytes,
        Err(code) => return code,
    };
    let Some(state) = state() else {
        return ERR_NOT_INIT;
    };
    state.tables = Some(bytes.to_vec());
    0
}

/// Upload one WAVE resource (`id` 1..=25) so `antics_init` can mark the
/// sound queue ready for that id. Returns 0 on success or a negative
/// error code.
#[no_mangle]
pub extern "C" fn antics_set_wave(id: u32, ptr: u32, len: u32) -> i32 {
    if !(1..=WAVE_SLOTS as u32).contains(&id) {
        return ERR_INVALID_ARG;
    }
    let bytes = match unsafe { input_bytes(ptr, len) } {
        Ok(bytes) => bytes,
        Err(code) => return code,
    };
    let Some(state) = state() else {
        return ERR_NOT_INIT;
    };
    state.waves[id as usize - 1] = bytes.to_vec();
    0
}

/// Pop the oldest queued sound id; -1 when the queue is empty.
#[no_mangle]
pub extern "C" fn antics_sound_pop() -> i32 {
    let Some(state) = state() else {
        return -1;
    };
    match state.runtime.sounds_mut().pop() {
        Some(id) => id as i32,
        None => -1,
    }
}

/// Pointer to the effective settings block, `u32[7]`: background,
/// clouds, waves, sounds (each 0/1), num_days, introduction, start_time.
/// Rebuilds on every call; read it before issuing another ABI call.
#[no_mangle]
pub extern "C" fn antics_settings_ptr() -> u32 {
    let Some(state) = state() else {
        return 0;
    };
    let settings = state.runtime.settings();
    state.settings_staging = [
        settings.background as u32,
        settings.clouds as u32,
        settings.waves as u32,
        settings.sounds as u32,
        settings.num_days as u32,
        settings.introduction as u32,
        settings.start_time as u32,
    ];
    debug_assert_eq!(state.settings_staging.len(), SETTINGS_SLOTS);
    state.settings_staging.as_ptr() as u32
}

/// Run the startup sequence (palette, intro background, actor
/// registration, sprite-table preload) with the host's wall clock.
/// Returns 0 on success or a negative error code.
#[no_mangle]
pub extern "C" fn antics_init(
    now_ms: u32,
    year: u16,
    month: u8,
    day: u8,
    hour: u8,
    minute: u8,
) -> i32 {
    let Some(state) = state() else {
        return ERR_NOT_INIT;
    };
    state.date = Date::new(year, month, day);
    state.hm = Hm::new(hour, minute);
    let PreviewState {
        archive,
        runtime,
        date,
        hm,
        waves,
        default_tables,
        tables,
        ..
    } = state;
    let wall = WallClock {
        now: now_ms,
        date: *date,
        hm: *hm,
    };
    let source = PreviewSource {
        archive: &*archive,
        waves: &*waves,
    };
    // The shell must upload the default pack's tables first; a host that
    // skips that call gets a distinct error instead of a generic format
    // failure deep inside init. An explicit upload wins over the
    // archive's `TABLES.ATBL` record, merged over this base.
    let base = match default_tables {
        Some(bytes) if !bytes.is_empty() => bytes,
        _ => return ERR_NOT_FOUND,
    };
    let mut resolved = match antics_assets::tables::Tables::parse(base) {
        Ok(parsed) => parsed,
        Err(error) => return runtime_code(RuntimeError::from(error)),
    };
    let overlay = match tables {
        Some(bytes) if !bytes.is_empty() => Some(bytes.as_slice()),
        _ => archive
            .get(TABLES_RECORD)
            .map(|record| record.payload.as_slice())
            .filter(|payload| !payload.is_empty()),
    };
    if let Some(blob) = overlay {
        match antics_assets::tables::Tables::parse(blob) {
            Ok(parsed) => resolved.merge(&parsed),
            Err(error) => return runtime_code(RuntimeError::from(error)),
        }
    }
    runtime.set_tables(resolved);
    match runtime.init(&source, &wall) {
        Ok(()) => 0,
        Err(error) => runtime_code(error),
    }
}

/// Advance the actor clock and run every due director step. Returns bit 0
/// set when the framebuffer holds dirty rectangles; on failure bit 31 is
/// set with the absolute error code in the low bits.
#[no_mangle]
pub extern "C" fn antics_tick(now_ms: u32) -> u32 {
    let Some(state) = state() else {
        return 0;
    };
    let PreviewState {
        archive,
        runtime,
        date,
        hm,
        waves,
        ..
    } = state;
    let wall = WallClock {
        now: now_ms,
        date: *date,
        hm: *hm,
    };
    let source = PreviewSource {
        archive: &*archive,
        waves: &*waves,
    };
    match runtime.tick(&source, &wall) {
        Ok(flags) => flags,
        Err(error) => TICK_ERROR | runtime_code(error).unsigned_abs(),
    }
}

/// Load a palette record by name and store its 16 expanded RGB entries
/// for the presenter.
#[no_mangle]
pub extern "C" fn antics_load_palette(name_ptr: u32, name_len: u32) -> i32 {
    let name = match unsafe { input_name(name_ptr, name_len) } {
        Ok(name) => name,
        Err(code) => return code,
    };
    let Some(state) = state() else {
        return ERR_NOT_INIT;
    };
    let Some(record) = state.archive.get(name) else {
        return ERR_NOT_FOUND;
    };
    match Palette::parse(&record.payload) {
        Ok(palette) => {
            state.runtime.framebuffer_mut().palette = palette.rgb16();
            0
        }
        Err(_) => ERR_FORMAT,
    }
}

/// Decode a scene record into the framebuffer for paused inspection:
/// rows are copied top-anchored (uncovered rows take the palette's black
/// index) and all three render planes are resynced so resuming the show
/// continues from the inspected backdrop instead of stale content.
#[no_mangle]
pub extern "C" fn antics_draw_scr(name_ptr: u32, name_len: u32) -> i32 {
    let name = match unsafe { input_name(name_ptr, name_len) } {
        Ok(name) => name,
        Err(code) => return code,
    };
    let Some(state) = state() else {
        return ERR_NOT_INIT;
    };
    let Some(record) = state.archive.get(name) else {
        return ERR_NOT_FOUND;
    };
    let scr = match Scr::parse(&record.payload) {
        Ok(scr) => scr,
        Err(_) => return ERR_FORMAT,
    };
    if scr.width != CANVAS_WIDTH || scr.height > CANVAS_HEIGHT {
        return ERR_UNSUPPORTED;
    }
    let runtime = &mut state.runtime;
    {
        let framebuffer = runtime.framebuffer_mut();
        let fill = framebuffer
            .palette
            .iter()
            .position(|rgb| *rgb == [0, 0, 0])
            .unwrap_or(0) as u8;
        framebuffer.pixels.fill(fill);
        framebuffer.pixels[..scr.pixels.len()].copy_from_slice(&scr.pixels);
        framebuffer.dirty_clear();
        framebuffer.mark_dirty(Rect::new(0, 0, CANVAS_WIDTH as i32, CANVAS_HEIGHT as i32));
    }
    let render = runtime.render_mut();
    for id in [BufferId::Shown, BufferId::Background, BufferId::Compose] {
        let plane = render.buffers.get_mut(id);
        plane.fill(0);
        plane[..scr.pixels.len()].copy_from_slice(&scr.pixels);
    }
    0
}

/// Pointer to the indexed 640×480 framebuffer (0 before archive setup).
#[no_mangle]
pub extern "C" fn antics_fb_ptr() -> u32 {
    match state() {
        Some(state) => state.runtime.framebuffer().pixels.as_ptr() as u32,
        None => 0,
    }
}

/// Native framebuffer width.
#[no_mangle]
pub extern "C" fn antics_fb_width() -> u16 {
    CANVAS_WIDTH
}

/// Native framebuffer height.
#[no_mangle]
pub extern "C" fn antics_fb_height() -> u16 {
    CANVAS_HEIGHT
}

/// Pointer to 16×3 expanded RGB8 palette bytes.
#[no_mangle]
pub extern "C" fn antics_palette_ptr() -> u32 {
    match state() {
        Some(state) => state.runtime.framebuffer().palette.as_ptr() as u32,
        None => 0,
    }
}

/// Number of pending dirty rectangles.
#[no_mangle]
pub extern "C" fn antics_dirty_count() -> u32 {
    match state() {
        Some(state) => state.runtime.framebuffer().dirty.len() as u32,
        None => 0,
    }
}

/// Pointer to the staging copy of the dirty rectangles, each `[u16 x, y,
/// w, h]`; rebuilt on every call from the runtime's rectangle list.
#[no_mangle]
pub extern "C" fn antics_dirty_ptr() -> u32 {
    let Some(state) = state() else {
        return 0;
    };
    state.dirty_staging.clear();
    for rect in &state.runtime.framebuffer().dirty {
        state.dirty_staging.push(rect.x.clamp(0, u16::MAX as i32) as u16);
        state.dirty_staging.push(rect.y.clamp(0, u16::MAX as i32) as u16);
        state.dirty_staging.push(rect.w.clamp(0, u16::MAX as i32) as u16);
        state.dirty_staging.push(rect.h.clamp(0, u16::MAX as i32) as u16);
    }
    state.dirty_staging.as_ptr() as u32
}

/// Clear pending dirty rectangles after the host has presented them.
#[no_mangle]
pub extern "C" fn antics_dirty_clear() {
    if let Some(state) = state() {
        state.runtime.framebuffer_mut().dirty_clear();
    }
}

/// Pointer to the execution status block, `u32[13]`:
/// scene, band, base scene, pending band (-1 = none), cursor, playlist
/// length, current record type (0xFFFFFFFF = none), running flag, frame
/// counter, cooldown, wipe sprite active, rebuild count, step count.
#[no_mangle]
pub extern "C" fn antics_debug_ptr() -> u32 {
    let Some(state) = state() else {
        return 0;
    };
    let runtime = &state.runtime;
    let record = runtime.current_record();
    let block = [
        runtime.scene() as u32,
        runtime.band() as u32,
        runtime.base_scene() as u32,
        runtime.pending_band().unwrap_or(-1) as i32 as u32,
        runtime.cursor() as u32,
        runtime.playlist().len() as u32,
        record.map_or(u32::MAX, |record| record.type_id as u32),
        runtime.record_running() as u32,
        runtime.frame_counter(),
        runtime.cooldown() as u32,
        runtime.wipe_active() as u32,
        runtime.rebuild_count(),
        runtime.step_count(),
    ];
    debug_assert_eq!(block.len(), DEBUG_SLOTS);
    state.debug_staging.clear();
    state.debug_staging.extend_from_slice(&block);
    state.debug_staging.as_ptr() as u32
}

/// Pointer to the newline-separated UTF-8 names of the resources currently
/// in use (active gag, sequences, files, objects and backdrop). Rebuilds on
/// every call; read it before issuing another ABI call.
#[no_mangle]
pub extern "C" fn antics_names_ptr() -> u32 {
    let Some(state) = state() else {
        return 0;
    };
    state.names_staging.clear();
    state
        .runtime
        .write_resource_names(&mut state.names_staging);
    state.names_staging.as_ptr() as u32
}

/// Length in bytes of the buffer returned by [`antics_names_ptr`].
#[no_mangle]
pub extern "C" fn antics_names_len() -> u32 {
    match state() {
        Some(state) => state.names_staging.len() as u32,
        None => 0,
    }
}

/// Allocate `len` bytes in wasm linear memory for host uploads.
#[no_mangle]
pub extern "C" fn antics_alloc(len: u32) -> u32 {
    let pointer = heap_alloc(len);
    if pointer.is_null() {
        0
    } else {
        pointer as usize as u32
    }
}

/// Free a buffer previously returned by [`antics_alloc`].
#[no_mangle]
pub extern "C" fn antics_free(pointer: u32, len: u32) {
    if pointer != 0 {
        heap_free(pointer as usize as *mut u8, len);
    }
}
