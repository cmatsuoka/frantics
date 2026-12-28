#![cfg_attr(not(test), no_std)]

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
