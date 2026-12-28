//! Single-threaded first-fit free-list global allocator over wasm linear
//! memory. Blocks live from `__heap_base` to the current memory end and are
//! grown with `memory.grow`; adjacent free blocks coalesce on free.

use core::alloc::{GlobalAlloc, Layout};
use core::cell::UnsafeCell;
use core::ptr;

const PAGE_SIZE: usize = 65536;
const MIN_ALIGN: usize = 8;
const PTR_SIZE: usize = size_of::<usize>();

const fn align_up(value: usize, align: usize) -> usize {
    (value + align - 1) & !(align - 1)
}

/// Free-list block header stored in place; `size` covers header + payload +
/// the pointer-to-block word kept just below the returned address.
#[repr(C)]
struct Header {
    size: usize,
    next: *mut Header,
}

const HEADER_SIZE: usize = size_of::<Header>();

/// Sorted-by-address free list plus the high-water mark of allocated memory.
struct HeapState {
    free: *mut Header,
    /// End of memory claimed by the heap (grows with `memory.grow`).
    end: usize,
    /// False until the first allocation seeds the list from `__heap_base`.
    started: bool,
}

struct LockedHeap(UnsafeCell<HeapState>);

unsafe impl Sync for LockedHeap {}

#[global_allocator]
static ALLOCATOR: LockedHeap = LockedHeap(UnsafeCell::new(HeapState {
    free: ptr::null_mut(),
    end: 0,
    started: false,
}));

unsafe extern "C" {
    static __heap_base: u8;
}

fn memory_size_bytes() -> usize {
    core::arch::wasm32::memory_size(0) * PAGE_SIZE
}

fn grow_memory(min_bytes: usize) -> bool {
    let pages = (min_bytes + PAGE_SIZE - 1) / PAGE_SIZE;
    if pages == 0 {
        return true;
    }
    core::arch::wasm32::memory_grow(0, pages) != usize::MAX
}

impl HeapState {
    unsafe fn ensure_started(&mut self) {
        if self.started {
            return;
        }
        self.started = true;
        let base = align_up(ptr::addr_of!(__heap_base) as usize, MIN_ALIGN);
        let memory_end = memory_size_bytes();
        self.end = base;
        if memory_end > base {
            self.insert_free(base, memory_end - base);
            self.end = memory_end;
        }
    }

    /// Inserts a free block, coalescing with adjacent neighbours in both
    /// directions to keep the list merge-sorted and fragmentation-free.
    unsafe fn insert_free(&mut self, address: usize, size: usize) {
        let size = size & !(MIN_ALIGN - 1);
        if size < HEADER_SIZE {
            return;
        }
        let mut prev: *mut Header = ptr::null_mut();
        let mut current = self.free;
        while !current.is_null() && (current as usize) < address {
            prev = current;
            current = (*current).next;
        }
        let mut merged_size = size;
        if !current.is_null() && address + merged_size == current as usize {
            merged_size += (*current).size;
            let following = (*current).next;
            if prev.is_null() {
                self.free = following;
            } else {
                (*prev).next = following;
            }
            current = following;
        }
        if !prev.is_null() && (prev as usize) + (*prev).size == address {
            (*prev).size += merged_size;
            (*prev).next = current;
            return;
        }
        let block = address as *mut Header;
        (*block).size = merged_size;
        (*block).next = current;
        if prev.is_null() {
            self.free = block;
        } else {
            (*prev).next = block;
        }
    }

    unsafe fn grow_for(&mut self, min_bytes: usize) -> bool {
        let required_end = match self.end.checked_add(min_bytes) {
            Some(value) => value,
            None => return false,
        };
        let current_memory = memory_size_bytes();
        let delta = required_end.saturating_sub(current_memory);
        if !grow_memory(delta) {
            return false;
        }
        let new_end = memory_size_bytes();
        let region_start = self.end;
        if new_end > region_start {
            self.insert_free(region_start, new_end - region_start);
            self.end = new_end;
        }
        true
    }

    /// First-fit search over the free list; extends linear memory (and
    /// retries) when no block is large enough.
    unsafe fn allocate(&mut self, layout: Layout) -> *mut u8 {
        self.ensure_started();
        let align = if layout.align() > MIN_ALIGN {
            layout.align()
        } else {
            MIN_ALIGN
        };
        let size = if layout.size() == 0 { 1 } else { layout.size() };

        loop {
            let mut prev: *mut Header = ptr::null_mut();
            let mut current = self.free;
            while !current.is_null() {
                let block_address = current as usize;
                let data_address = align_up(block_address + HEADER_SIZE + PTR_SIZE, align);
                let Some(total) = (data_address - block_address).checked_add(size) else {
                    return ptr::null_mut();
                };
                let total = align_up(total, MIN_ALIGN);
                let block_size = (*current).size;
                if block_size >= total {
                    let next = (*current).next;
                    if prev.is_null() {
                        self.free = next;
                    } else {
                        (*prev).next = next;
                    }
                    let used = if block_size - total >= HEADER_SIZE {
                        self.insert_free(block_address + total, block_size - total);
                        total
                    } else {
                        block_size
                    };
                    (*current).size = used;
                    (*current).next = ptr::null_mut();
                    ptr::write_unaligned((data_address - PTR_SIZE) as *mut usize, block_address);
                    return data_address as *mut u8;
                }
                prev = current;
                current = (*current).next;
            }

            let start = self.end;
            let data_address = align_up(start + HEADER_SIZE + PTR_SIZE, align);
            let Some(total) = (data_address - start).checked_add(size) else {
                return ptr::null_mut();
            };
            let total = align_up(total, MIN_ALIGN);
            if !self.grow_for(total) {
                return ptr::null_mut();
            }
        }
    }

    /// Recovers the block address from the pointer-to-block word below the
    /// returned address and returns the whole block to the free list.
    unsafe fn deallocate(&mut self, pointer: *mut u8) {
        if pointer.is_null() {
            return;
        }
        let address = pointer as usize;
        let block_address = ptr::read_unaligned((address - PTR_SIZE) as *const usize);
        let header = block_address as *mut Header;
        let size = (*header).size;
        self.insert_free(block_address, size);
    }
}

unsafe impl GlobalAlloc for LockedHeap {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let state = &mut *self.0.get();
        state.allocate(layout)
    }

    unsafe fn dealloc(&self, pointer: *mut u8, _layout: Layout) {
        let state = &mut *self.0.get();
        state.deallocate(pointer);
    }
}

/// Allocate `len` bytes with the heap's minimum alignment (8).
pub fn heap_alloc(len: u32) -> *mut u8 {
    if len == 0 {
        return ptr::null_mut();
    }
    let Ok(layout) = Layout::from_size_align(len as usize, MIN_ALIGN) else {
        return ptr::null_mut();
    };
    unsafe { ALLOCATOR.alloc(layout) }
}

/// Free a pointer returned by [`heap_alloc`]; `len` is retained for ABI
/// symmetry (the block header stores the real size).
pub fn heap_free(pointer: *mut u8, len: u32) {
    if pointer.is_null() || len == 0 {
        return;
    }
    let Ok(layout) = Layout::from_size_align(len as usize, MIN_ALIGN) else {
        return;
    };
    unsafe { ALLOCATOR.dealloc(pointer, layout) }
}
