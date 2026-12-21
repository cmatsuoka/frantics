//! `antics-wasm` — cdylib exposing the C ABI and host shell to the browser.
//!
//! No `wasm-bindgen`; exports are plain `extern "C"` functions and the
//! module has zero imports.

#![no_std]

extern crate alloc as alloc_lib;

mod abi;
mod alloc;

use core::panic::PanicInfo;

#[panic_handler]
fn panic(_info: &PanicInfo) -> ! {
    core::arch::wasm32::unreachable()
}
