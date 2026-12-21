//! C ABI exported from the wasm module for the browser host.
//!
//! This is an early preview subset: the host uploads the archive, asks for
//! the palette and one SCR to be decoded into an indexed 640×480
//! framebuffer, then reads the framebuffer/palette/dirty outputs back out of
//! linear memory. This preview subset predates the full runtime ABI and
//! tick loop.

use core::cell::UnsafeCell;
use crate::alloc::{heap_alloc, heap_free};
use core::slice;

use alloc_lib::vec;
use alloc_lib::vec::Vec;
use antics_assets::archive::Archive;
use antics_assets::pal::Palette;
use antics_assets::scr::Scr;

const CANVAS_WIDTH: u16 = 640;
const CANVAS_HEIGHT: u16 = 480;
const PAGE_SIZE: usize = 65_536;

pub const ERR_NOT_INIT: i32 = -1;
pub const ERR_INVALID_ARG: i32 = -2;
pub const ERR_NOT_FOUND: i32 = -3;
pub const ERR_FORMAT: i32 = -4;
pub const ERR_UNSUPPORTED: i32 = -5;

/// Everything the preview keeps alive between ABI calls.
struct PreviewState {
    archive: Archive,
    palette: [[u8; 3]; 16],
    framebuffer: Vec<u8>,
    dirty: [u16; 4],
    dirty_count: u32,
}

/// Single-threaded wasm global state; `UnsafeCell` avoids `static mut`
/// borrow rules while keeping the host-facing accessor simple.
struct SyncState(UnsafeCell<Option<PreviewState>>);

unsafe impl Sync for SyncState {}

static STATE: SyncState = SyncState(UnsafeCell::new(None));

fn state() -> &'static mut Option<PreviewState> {
    unsafe { &mut *STATE.0.get() }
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
    *state() = None;
}

/// Parse `map`/`data` and install the archive for subsequent preview calls.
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
    // Allocate the stage once so the pointer returned by `antics_fb_ptr`
    // stays stable; drawing overwrites it in place.
    let mut framebuffer = vec![0u8; CANVAS_WIDTH as usize * CANVAS_HEIGHT as usize];
    framebuffer.shrink_to_fit();
    *state() = Some(PreviewState {
        archive,
        palette: [[0; 3]; 16],
        framebuffer,
        dirty: [0; 4],
        dirty_count: 0,
    });
    0
}

/// Load a palette record by name and store its 16 expanded RGB entries for
/// the presenter.
#[no_mangle]
pub extern "C" fn antics_load_palette(name_ptr: u32, name_len: u32) -> i32 {
    let name = match unsafe { input_name(name_ptr, name_len) } {
        Ok(name) => name,
        Err(code) => return code,
    };
    let Some(state) = state().as_mut() else {
        return ERR_NOT_INIT;
    };
    let Some(record) = state.archive.get(name) else {
        return ERR_NOT_FOUND;
    };
    match Palette::parse(&record.payload) {
        Ok(palette) => {
            state.palette = palette.rgb16();
            0
        }
        Err(_) => ERR_FORMAT,
    }
}

/// Decode a scene record and compose it top-anchored into the 640×480
/// framebuffer, marking the whole stage dirty. Rows not covered by a
/// 640×350 backdrop are filled with the palette's black index (preview
/// placeholder for the runtime's still-open backdrop-fill decision).
#[no_mangle]
pub extern "C" fn antics_draw_scr(name_ptr: u32, name_len: u32) -> i32 {
    let name = match unsafe { input_name(name_ptr, name_len) } {
        Ok(name) => name,
        Err(code) => return code,
    };
    let Some(state) = state().as_mut() else {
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
    let fill = state
        .palette
        .iter()
        .position(|rgb| *rgb == [0, 0, 0])
        .unwrap_or(0) as u8;
    state.framebuffer.fill(fill);
    state.framebuffer[..scr.pixels.len()].copy_from_slice(&scr.pixels);
    state.dirty = [0, 0, CANVAS_WIDTH, CANVAS_HEIGHT];
    state.dirty_count = 1;
    0
}

/// Pointer to the indexed 640×480 framebuffer (0 before archive setup).
#[no_mangle]
pub extern "C" fn antics_fb_ptr() -> u32 {
    match state().as_ref() {
        Some(state) => state.framebuffer.as_ptr() as u32,
        None => 0,
    }
}

/// Native framebuffer width (fixed 640 for the preview stage).
#[no_mangle]
pub extern "C" fn antics_fb_width() -> u16 {
    CANVAS_WIDTH
}

/// Native framebuffer height (fixed 480 for the preview stage).
#[no_mangle]
pub extern "C" fn antics_fb_height() -> u16 {
    CANVAS_HEIGHT
}

/// Pointer to 16×3 expanded RGB8 palette bytes.
#[no_mangle]
pub extern "C" fn antics_palette_ptr() -> u32 {
    match state().as_ref() {
        Some(state) => state.palette.as_ptr() as u32,
        None => 0,
    }
}

/// Number of pending dirty rectangles (`[u16 x, y, w, h]` each).
#[no_mangle]
pub extern "C" fn antics_dirty_count() -> u32 {
    match state().as_ref() {
        Some(state) => state.dirty_count,
        None => 0,
    }
}

/// Pointer to the dirty-rectangle array.
#[no_mangle]
pub extern "C" fn antics_dirty_ptr() -> u32 {
    match state().as_ref() {
        Some(state) => state.dirty.as_ptr() as u32,
        None => 0,
    }
}

/// Clear pending dirty rectangles after the host has presented them.
#[no_mangle]
pub extern "C" fn antics_dirty_clear() {
    if let Some(state) = state().as_mut() {
        state.dirty_count = 0;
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
