//! The interface's side of the live engine values in the browser ([`engine::cell::Table`]): a `SharedArrayBuffer` of
//! 64-bit slots the page hands to both workers, read and written with `Atomics`. The interface allocates the slots
//! (a free list here; the engine worker allocates only for values it mirrors, from its own half); the engine worker maps the same buffer (`web-app` binary `engine-worker`, imports
//! `cell_load`/`cell_store`/`cell_add`), so a `Cancel`, `Generation` or `Latest` written here is seen by the running
//! job there.
//!
//! Only the browser build (`wasm32-unknown-unknown`) has this module.

use std::cell::RefCell;

use wasm_bindgen::prelude::*;

#[wasm_bindgen]
extern "C" {
    // `Atomics` on a BigInt64Array with a plain number as index (js-sys passes the index of `load_bigint` as a BigInt,
    // which `Atomics.load` refuses)
    #[wasm_bindgen(js_namespace = Atomics, js_name = load)]
    fn atomics_load(a: &js_sys::BigInt64Array, i: u32) -> i64;
    #[wasm_bindgen(js_namespace = Atomics, js_name = store)]
    fn atomics_store(a: &js_sys::BigInt64Array, i: u32, v: i64) -> i64;
    #[wasm_bindgen(js_namespace = Atomics, js_name = add)]
    fn atomics_add(a: &js_sys::BigInt64Array, i: u32, v: i64) -> i64;
}

thread_local! {
    /// the slots (`BigInt64Array` on the page's buffer); the interface module has one thread
    static SLOTS: RefCell<Option<js_sys::BigInt64Array>> = const { RefCell::new(None) };
    /// free slots (slot 0 is never handed out: an unset slot number must not hit a live cell)
    static FREE: RefCell<Vec<u32>> = const { RefCell::new(Vec::new()) };
}

struct Cells;

fn with<R>(f: impl FnOnce(&js_sys::BigInt64Array) -> R) -> R {
    SLOTS.with(|s| f(s.borrow().as_ref().expect("cell table installed")))
}

impl engine::cell::Table for Cells {
    fn load(&self, slot: u32) -> u64 {
        with(|a| atomics_load(a, slot) as u64)
    }
    fn store(&self, slot: u32, v: u64) {
        with(|a| {
            atomics_store(a, slot, v as i64);
        })
    }
    fn fetch_add(&self, slot: u32, v: u64) -> u64 {
        with(|a| atomics_add(a, slot, v as i64) as u64)
    }
    fn alloc(&self) -> Option<u32> {
        FREE.with(|f| f.borrow_mut().pop())
    }
    fn free(&self, slot: u32) {
        FREE.with(|f| f.borrow_mut().push(slot));
    }
}

/// Map the page's cell buffer and use it for every cell from now on (once, at the start of the interface).
pub fn install(buffer: js_sys::SharedArrayBuffer) {
    let slots = js_sys::BigInt64Array::new(&buffer);
    let n = slots.length();
    SLOTS.with(|s| *s.borrow_mut() = Some(slots));
    // handed out from the low end of the interface's range (the upper half is the engine's, `engine::cell::core_slots`)
    FREE.with(|f| *f.borrow_mut() = engine::cell::interface_slots(n).rev().collect());
    static TABLE: Cells = Cells;
    engine::cell::install(&TABLE);
    // the memory that limits the work is the computing core's (4 GB address space), not the computer's
    pools::platform::install_memory_probe(core_free_memory, 4 << 30); // the core's `--max-memory` (build.sh)
}

/// Bytes the computing core has left (it writes them to [`engine::cell::memory_slot`]); `None` until it started.
fn core_free_memory() -> Option<u64> {
    let v = with(|a| atomics_load(a, engine::cell::memory_slot(a.length())) as u64);
    (v != 0).then_some(v)
}
