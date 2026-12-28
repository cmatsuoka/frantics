#![cfg_attr(not(test), no_std)]

//! Setup-time helpers for the WASM target.
//!
//! Exposes a small C ABI for streaming ZIP extraction and archive validation,
//! plus a single-threaded first-fit free-list heap over wasm linear memory.
//! The core
//! logic lives in `zip`, `inflate`, `crc32`, and `reader`; the wasm-specific
//! bits live in `abi` and `heap`.

extern crate alloc as alloc_lib;

mod crc32;
mod error;
mod inflate;
mod reader;
mod zip;

#[cfg(target_arch = "wasm32")]
mod abi;
#[cfg(target_arch = "wasm32")]
mod heap;

#[cfg(all(target_arch = "wasm32", not(test)))]
use core::panic::PanicInfo;

#[cfg(all(target_arch = "wasm32", not(test)))]
#[panic_handler]
fn panic(_info: &PanicInfo) -> ! {
    core::arch::wasm32::unreachable()
}
