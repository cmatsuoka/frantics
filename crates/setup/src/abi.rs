//! C ABI surface for the setup helper, compiled only for wasm32.
//!
//! The host drives one [`ZipStream`] at a time: reset, register wants, feed
//! downloaded chunks, then poll completion and read extracted entries through
//! pointer/length pairs into linear memory. Pointer arguments are validated
//! against the current memory size; fallible entry points return negative
//! codes (the read-only getters report 0 for an out-of-range or
//! uninitialized stream instead).

use core::cell::UnsafeCell;
use core::slice;

use antics_assets::archive::Archive;

use crate::error::Error;
use crate::heap::{heap_alloc, heap_free};
use crate::zip::ZipStream;

const PAGE_SIZE: usize = 65_536;

/// Negative return codes shared by every entry point.
const ERR_NOT_INIT: i32 = -1;
const ERR_INVALID_ARG: i32 = -2;
const ERR_FORMAT: i32 = -4;
const ERR_UNSUPPORTED: i32 = -5;
const ERR_TRUNCATED: i32 = -6;
const ERR_TOO_LARGE: i32 = -7;

/// Single global stream slot; wasm is single-threaded, so the `Sync` impl is
/// a formality that lets the static exist.
struct SyncState(UnsafeCell<Option<ZipStream>>);

unsafe impl Sync for SyncState {}

static STATE: SyncState = SyncState(UnsafeCell::new(None));

fn state() -> &'static mut Option<ZipStream> {
    unsafe { &mut *STATE.0.get() }
}

fn error_code(error: Error) -> i32 {
    match error {
        Error::Format => ERR_FORMAT,
        Error::Unsupported => ERR_UNSUPPORTED,
        Error::Truncated => ERR_TRUNCATED,
        Error::TooLarge => ERR_TOO_LARGE,
    }
}

fn memory_size_bytes() -> usize {
    core::arch::wasm32::memory_size(0) * PAGE_SIZE
}

/// Validates a host-provided pointer/length pair against current linear
/// memory before borrowing it as a slice.
unsafe fn input_bytes<'a>(pointer: u32, len: u32) -> Result<&'a [u8], i32> {
    if len == 0 {
        return Ok(&[]);
    }
    let end = pointer as u64 + len as u64;
    if pointer == 0 || end > memory_size_bytes() as u64 {
        return Err(ERR_INVALID_ARG);
    }
    Ok(slice::from_raw_parts(pointer as *const u8, len as usize))
}

/// Installs a fresh stream; must be called before any other entry point.
#[no_mangle]
pub extern "C" fn antics_setup_reset() {
    *state() = Some(ZipStream::new());
}

/// Registers a wanted entry name (lowercased basename matching).
#[no_mangle]
pub extern "C" fn antics_setup_want(pointer: u32, len: u32) -> i32 {
    let name = match unsafe { input_bytes(pointer, len) } {
        Ok(bytes) => bytes,
        Err(code) => return code,
    };
    let Some(stream) = state().as_mut() else {
        return ERR_NOT_INIT;
    };
    stream.want(name);
    0
}

/// Feeds one chunk of the archive; parses as far as the chunk allows.
#[no_mangle]
pub extern "C" fn antics_setup_feed(pointer: u32, len: u32) -> i32 {
    let bytes = match unsafe { input_bytes(pointer, len) } {
        Ok(bytes) => bytes,
        Err(code) => return code,
    };
    let Some(stream) = state().as_mut() else {
        return ERR_NOT_INIT;
    };
    match stream.feed(bytes) {
        Ok(()) => 0,
        Err(error) => error_code(error),
    }
}

/// True once every wanted entry has been found.
#[no_mangle]
pub extern "C" fn antics_setup_complete() -> i32 {
    match state().as_ref() {
        Some(stream) => stream.complete() as i32,
        None => ERR_NOT_INIT,
    }
}

/// Validates the outcome after feeding stops (see [`ZipStream::finish`]).
#[no_mangle]
pub extern "C" fn antics_setup_finish() -> i32 {
    match state().as_ref() {
        Some(stream) => match stream.finish() {
            Ok(()) => 0,
            Err(error) => error_code(error),
        },
        None => ERR_NOT_INIT,
    }
}

/// Number of entries extracted so far.
#[no_mangle]
pub extern "C" fn antics_setup_entry_count() -> u32 {
    match state().as_ref() {
        Some(stream) => stream.entries().len() as u32,
        None => 0,
    }
}

/// Linear-memory pointer of entry `index`'s name (0 if out of range or empty).
#[no_mangle]
pub extern "C" fn antics_setup_entry_name_ptr(index: u32) -> u32 {
    let Some(entry) = state()
        .as_ref()
        .and_then(|stream| stream.entries().get(index as usize))
    else {
        return 0;
    };
    if entry.name.is_empty() {
        0
    } else {
        entry.name.as_ptr() as u32
    }
}

/// Length of entry `index`'s name (0 if out of range).
#[no_mangle]
pub extern "C" fn antics_setup_entry_name_len(index: u32) -> u32 {
    state()
        .as_ref()
        .and_then(|stream| stream.entries().get(index as usize))
        .map_or(0, |entry| entry.name.len() as u32)
}

/// Linear-memory pointer of entry `index`'s payload (0 if out of range or empty).
#[no_mangle]
pub extern "C" fn antics_setup_entry_data_ptr(index: u32) -> u32 {
    let Some(entry) = state()
        .as_ref()
        .and_then(|stream| stream.entries().get(index as usize))
    else {
        return 0;
    };
    if entry.data.is_empty() {
        0
    } else {
        entry.data.as_ptr() as u32
    }
}

/// Length of entry `index`'s payload (0 if out of range).
#[no_mangle]
pub extern "C" fn antics_setup_entry_data_len(index: u32) -> u32 {
    state()
        .as_ref()
        .and_then(|stream| stream.entries().get(index as usize))
        .map_or(0, |entry| entry.data.len() as u32)
}

/// Parses a complete archive from an in-memory map + data pair; 0 on success.
#[no_mangle]
pub extern "C" fn antics_setup_validate_archive(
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
    match Archive::parse(map, data) {
        Ok(_) => 0,
        Err(_) => ERR_FORMAT,
    }
}

/// Allocates `len` bytes from the setup heap (8-byte aligned); 0 on failure.
#[no_mangle]
pub extern "C" fn antics_setup_alloc(len: u32) -> u32 {
    let pointer = heap_alloc(len);
    if pointer.is_null() {
        0
    } else {
        pointer as usize as u32
    }
}

/// Frees a pointer returned by [`antics_setup_alloc`].
#[no_mangle]
pub extern "C" fn antics_setup_free(pointer: u32, len: u32) {
    if pointer != 0 {
        heap_free(pointer as usize as *mut u8, len);
    }
}
