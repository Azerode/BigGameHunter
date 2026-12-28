//! Memory for the Linux build that needs nothing of the system. The allocator
//! of its C library has one lock for all the threads, which then mostly wait
//! for each other: a program that is read in half a minute took several.
//!
//! Small blocks come from lists by size. Each thread uses the lists of one
//! shelf, so it rarely waits. A shelf with too many free blocks gives a chain of
//! them to the store, where the other shelves look before they ask the system.

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::ptr::null_mut;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;

/// Larger blocks come from the system directly.
const LARGEST: usize = 512 << 10;
const CLASSES: usize = 100;
const SHELVES: usize = 32;

/// What a free block holds.
struct Free {
    next: *mut Free,
    /// The next chain, in the first block of one that is in the store.
    chain: *mut Free,
}

#[derive(Clone, Copy)]
struct List {
    first: *mut Free,
    length: usize,
}

struct Shelf([List; CLASSES]);

struct Store([*mut Free; CLASSES]);

// SAFETY: the lists own their free blocks, which nothing else uses, and are
// only reached through a lock.
unsafe impl Send for Shelf {}
unsafe impl Send for Store {}

pub struct Memory {
    shelves: [Mutex<Shelf>; SHELVES],
    store: Mutex<Store>,
}

thread_local! {
    static SHELF: Cell<usize> = const { Cell::new(usize::MAX) };
}

/// The shelf of this thread. Threads that start one after the other have
/// different ones.
fn shelf() -> usize {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let known = SHELF.try_with(|s| {
        if s.get() == usize::MAX {
            s.set(NEXT.fetch_add(1, Ordering::Relaxed) % SHELVES);
        }
        s.get()
    });
    known.unwrap_or(0)
}

/// The list for blocks of a size, and the size of all the blocks in it: steps
/// of 16 bytes at first, then four steps between powers of two.
fn class(size: usize) -> (usize, usize) {
    if size <= 1024 {
        let step = size.max(1).div_ceil(16);
        return (step - 1, step * 16);
    }
    let power = (size - 1).ilog2() as usize;
    let quarter = (size - 1) >> (power - 2) & 3;
    (64 + (power - 10) * 4 + quarter, (5 + quarter) << (power - 2))
}

/// Blocks that move together between a shelf, the store and the system.
fn batch(size: usize) -> usize {
    (16_usize << 10).div_ceil(size).min(128)
}

fn small(layout: &Layout) -> bool {
    layout.size() <= LARGEST && layout.align() <= 16
}

impl Memory {
    pub const fn new() -> Memory {
        const EMPTY: Mutex<Shelf> = Mutex::new(Shelf([List { first: null_mut(), length: 0 }; CLASSES]));
        Memory { shelves: [EMPTY; SHELVES], store: Mutex::new(Store([null_mut(); CLASSES])) }
    }

    /// A chain of free blocks and its length: one that another thread gave, or
    /// new ones. Nothing when the system has no memory left.
    fn chain(&self, class: usize, size: usize) -> List {
        let mut store = self.store.lock().unwrap_or_else(|e| e.into_inner());
        let first = store.0[class];
        if !first.is_null() {
            // SAFETY: a chain in the store starts with a free block.
            store.0[class] = unsafe { (*first).chain };
            return List { first, length: batch(size) };
        }
        drop(store);
        let count = batch(size);
        // SAFETY: the layout is not empty, and every block lies inside what the
        // system gave, at a multiple of 16 bytes.
        unsafe {
            let start = System.alloc(Layout::from_size_align_unchecked(count * size, 16));
            if start.is_null() {
                return List { first: null_mut(), length: 0 };
            }
            let mut first = null_mut();
            for i in (0..count).rev() {
                let block = start.add(i * size).cast::<Free>();
                block.write(Free { next: first, chain: null_mut() });
                first = block;
            }
            List { first, length: count }
        }
    }

    /// Takes a chain off a list that has two, for the threads that need it.
    fn give(&self, list: &mut List, class: usize, size: usize) {
        let first = list.first;
        let mut last = first;
        // SAFETY: the list has more blocks than the chain.
        unsafe {
            for _ in 1..batch(size) {
                last = (*last).next;
            }
            list.first = (*last).next;
            list.length -= batch(size);
            (*last).next = null_mut();
            let mut store = self.store.lock().unwrap_or_else(|e| e.into_inner());
            (*first).chain = store.0[class];
            store.0[class] = first;
        }
    }
}

// SAFETY: a block is in one list at a time and leaves it when it is given. It
// is as large and as aligned as was asked, and `class` finds the list again
// from the same layout.
unsafe impl GlobalAlloc for Memory {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        if !small(&layout) {
            return System.alloc(layout);
        }
        let (class, size) = class(layout.size());
        let mut shelf = self.shelves[shelf()].lock().unwrap_or_else(|e| e.into_inner());
        let list = &mut shelf.0[class];
        if list.first.is_null() {
            *list = self.chain(class, size);
            if list.first.is_null() {
                return null_mut();
            }
        }
        let block = list.first;
        list.first = (*block).next;
        list.length -= 1;
        block.cast()
    }

    unsafe fn dealloc(&self, block: *mut u8, layout: Layout) {
        if !small(&layout) {
            return System.dealloc(block, layout);
        }
        let (class, size) = class(layout.size());
        let mut shelf = self.shelves[shelf()].lock().unwrap_or_else(|e| e.into_inner());
        let list = &mut shelf.0[class];
        let block = block.cast::<Free>();
        block.write(Free { next: list.first, chain: null_mut() });
        list.first = block;
        list.length += 1;
        if list.length > 2 * batch(size) {
            self.give(list, class, size);
        }
    }

    unsafe fn realloc(&self, block: *mut u8, layout: Layout, size: usize) -> *mut u8 {
        let wanted = Layout::from_size_align_unchecked(size, layout.align());
        match (small(&layout), small(&wanted)) {
            (false, false) => return System.realloc(block, layout, size),
            (true, true) if class(layout.size()) == class(size) => return block,
            _ => {}
        }
        let new = self.alloc(wanted);
        if !new.is_null() {
            std::ptr::copy_nonoverlapping(block, new, layout.size().min(size));
            self.dealloc(block, layout);
        }
        new
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classes_hold_their_sizes() {
        let mut before = (0, 0);
        for size in 0..=LARGEST {
            let (class, room) = class(size);
            assert!(room >= size && room % 16 == 0 && room <= size.max(64) * 5 / 4 + 16, "{size} {room}");
            assert!(class == before.0 && room == before.1 || room > before.1 && (class == before.0 + 1 || size == 0), "{size}");
            before = (class, room);
        }
        assert_eq!(before, (CLASSES - 1, LARGEST));
    }

    /// Blocks keep what is written in them, also when another thread frees them.
    #[test]
    fn blocks_are_never_shared() {
        static MEMORY: Memory = Memory::new();
        let layout = |size| Layout::from_size_align(size, 8).unwrap();
        let (send, receive) = std::sync::mpsc::channel::<(usize, usize, u8)>();
        let check = |(block, size, mark): (usize, usize, u8)| {
            // SAFETY: the block was given with this size and is freed once.
            unsafe {
                assert!(std::slice::from_raw_parts(block as *const u8, size).iter().all(|b| *b == mark));
                MEMORY.dealloc(block as *mut u8, layout(size));
            }
        };
        std::thread::scope(|scope| {
            for t in 0..4_usize {
                let send = send.clone();
                scope.spawn(move || {
                    let mut own = Vec::new();
                    for i in 0..20_000_usize {
                        let (size, mark) = (1 + i * (7 + t) % if i % 100 == 0 { 50_000 } else { 700 }, (i * 5 + t) as u8);
                        let larger = size + i % 90;
                        // SAFETY: only the bytes that were asked for are written.
                        let block = unsafe {
                            let block = MEMORY.alloc(layout(size));
                            block.write_bytes(mark, size);
                            let block = MEMORY.realloc(block, layout(size), larger);
                            block.add(size).write_bytes(mark, larger - size);
                            block as usize
                        };
                        assert_eq!(block % 8, 0);
                        if i % 3 == 0 { send.send((block, larger, mark)).unwrap() } else { own.push((block, larger, mark)) }
                        if i % 5 == 4 {
                            check(own.swap_remove(i % own.len()));
                        }
                    }
                    own.into_iter().for_each(check);
                });
            }
            drop(send);
            receive.iter().for_each(check);
        });
    }
}
