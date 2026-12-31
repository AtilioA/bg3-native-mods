//! Snapshot speedups: larger save arenas, level packing on a second thread and a cache of parent checks.
use crate::{
    function, membership,
    patch::{self, BytePatch, JUMP, Plan},
    repack, strided,
};
use core::{
    cell::{Cell, RefCell},
    sync::atomic::{AtomicUsize, Ordering},
};
use mod_core::address::CALL;

static GAME: AtomicUsize = AtomicUsize::new(0);
const COLLECT_ENTITIES_FN: usize = 0x2b2_b580;
const COLLECT_STEP2_FN: usize = 0x2b2_d0e0;
type Collect3Fn = unsafe extern "system" fn(*mut u8, *mut u8, *mut u8);

/// `mov r8d, 0x4000` (16 KiB initial slab for the ECS snapshot `LinearAllocator`).
pub(crate) const ECS_SLAB_SITE: usize = 0x3f9_68f0;
pub(crate) const ECS_SLAB_STOCK: [u8; 6] = [0x41, 0xb8, 0x00, 0x40, 0x00, 0x00];
const ECS_SLAB_32MIB: [u8; 6] = [0x41, 0xb8, 0x00, 0x00, 0x00, 0x02];

/// `mov edx, 0x8000` (32 KiB value-pool chunk unit in `SavegameVisitor` ctor `0x2a3d670`).
pub(crate) const VISITOR_VAL_CHUNK_SITE: usize = 0x2a3_d6fe;
pub(crate) const VISITOR_VAL_CHUNK_STOCK: [u8; 5] = [0xba, 0x00, 0x80, 0x00, 0x00];
const VISITOR_VAL_CHUNK_256KIB: [u8; 5] = [0xba, 0x00, 0x00, 0x04, 0x00];

pub(crate) const LEVEL_PAIR_SITE: usize = 0x2b2_8581;
pub(crate) const LEVEL_PAIR_STOCK: [u8; 17] = [
    0xe8, 0xfa, 0x2f, 0, 0, 0x48, 0x8b, 0xd7, 0x48, 0x8b, 0x4e, 0x20, 0xe8, 0xee, 0x87, 0x55, 0,
];
pub(crate) const LSMF_PACK_SITE: (usize, usize) = (0x3f9_728f, 0x40e_1d70);
const CHARS_ITEMS_FN: usize = 0x308_0d80;

type CollectFn = unsafe extern "system" fn(*mut u8, *mut u8, *mut u8, *mut u8, *mut u8);
type PackFn = unsafe extern "system" fn(*mut u8, *mut u8, *const u8);
type CharsItemsFn = unsafe extern "system" fn(*mut u8, *mut u8);

#[derive(Clone, Copy)]
struct LevelWrite {
    manager: *mut u8,
    visitor: *mut u8,
}

impl LevelWrite {
    unsafe fn characters(self) {
        let addr = GAME.load(Ordering::Acquire).wrapping_add(CHARS_ITEMS_FN);
        // SAFETY: reproduce the two register loads and call at 0x2b28586..0x2b28592.
        unsafe {
            let write = function!(addr => CharsItemsFn);
            write(self.manager.add(0x20).cast::<*mut u8>().read_unaligned(), self.visitor);
        }
    }
}

thread_local! {
    static LEVEL_WRITE: Cell<Option<LevelWrite>> = const { Cell::new(None) };
}

pub(crate) fn install(plan: &mut Plan, base: usize) {
    GAME.store(base, Ordering::Release);
    let arenas = [
        BytePatch {
            at: base.wrapping_add(ECS_SLAB_SITE),
            expected: &ECS_SLAB_STOCK,
            replacement: &ECS_SLAB_32MIB,
        },
        BytePatch {
            at: base.wrapping_add(VISITOR_VAL_CHUNK_SITE),
            expected: &VISITOR_VAL_CHUNK_STOCK,
            replacement: &VISITOR_VAL_CHUNK_256KIB,
        },
    ];
    // SAFETY: the image is pinned, and the plan checks the stock bytes or call targets.
    unsafe {
        // Both allocators keep their size in the object, so a reload can change it between saves.
        let result = plan.bytes(&arenas);
        plan.check("save arenas", result);
        // 30bc6dd tail-calls 3604730 with r9b=1. Only the item collector and the prepass start a pass.
        let result = install_group(
            plan,
            base,
            &[
                (STEP2_SITE.0, STEP2_SITE.1, step2_hook as *const ()),
                (PREPASS_SITE.0, PREPASS_SITE.1, prepass_hook as *const ()),
            ],
            (ITEM_PARENT_SITE, &ITEM_PARENT_STOCK, parent_hook as *const (), JUMP),
        );
        plan.check("parent cache", result);
        // The level hook replaces both calls, so it needs the pack hook.
        let result = install_group(
            plan,
            base,
            &[(LSMF_PACK_SITE.0, LSMF_PACK_SITE.1, pack_hook as *const ())],
            (LEVEL_PAIR_SITE, &LEVEL_PAIR_STOCK, level_hook as *const (), CALL),
        );
        plan.check("parallel level pack", result);
        let result = membership::install(plan, base);
        plan.check("component membership", result);
        let result = strided::install(plan, base);
        plan.check("level grid", result);
    }
}

/// Redirects `calls` and replaces one instruction sequence with a branch, or changes nothing.
unsafe fn install_group(
    plan: &mut Plan,
    base: usize,
    calls: &[(usize, usize, *const ())],
    (site, stock, hook, op): (usize, &[u8], *const (), u8),
) -> Result<(), patch::Error> {
    let at = base.wrapping_add(site);
    let bytes = plan.branch(at, stock.len(), hook as usize, op)?;
    let branch = BytePatch {
        at,
        expected: stock,
        replacement: &bytes,
    };
    // SAFETY: inherited pinned site contract.
    unsafe { plan.calls(base, calls, Some(branch)) }
}

unsafe extern "system" fn level_hook(
    manager: *mut u8,
    world: *mut u8,
    level: *mut u8,
    filter: *mut u8,
    visitor: *mut u8,
) {
    // SAFETY: verified original level collector target.
    let collect = unsafe { function!(GAME.load(Ordering::Acquire).wrapping_add(COLLECT_ENTITIES_FN) => CollectFn) };
    let previous = LEVEL_WRITE.replace(Some(LevelWrite { manager, visitor }));
    // SAFETY: forward all five arguments, including the visitor on the caller's stack.
    unsafe { collect(manager, world, level, filter, visitor) };
    if let Some(write) = LEVEL_WRITE.replace(previous) {
        // SAFETY: no pack, small pack, or worker unavailable: preserve stock call order.
        unsafe { write.characters() };
    }
}

unsafe extern "system" fn pack_hook(arena: *mut u8, out: *mut u8, root: *const u8) {
    // SAFETY: original verified pack target; the root at rbp-0x59 is not naturally aligned.
    let pack = unsafe { function!(GAME.load(Ordering::Acquire).wrapping_add(LSMF_PACK_SITE.1) => PackFn) };
    if let Some(write) = LEVEL_WRITE.get()
        // SAFETY: the level collector uses manager->serializer->components->arena (2b2b75e, 2a3bafd, 3f9725f).
        && unsafe {
            let serializer = write.manager.add(0x18).cast::<*mut u8>().read_unaligned();
            let components = serializer.add(0x28).cast::<*mut u8>().read_unaligned();
            components.add(0x20).cast::<*mut u8>().read_unaligned() == arena && arena.add(0xa4).cast::<i32>().read_unaligned() >= 128
        }
    {
        let args = (arena as usize, out as usize, root as usize);
        let ran = std::thread::scope(|scope| {
            // hot: scoped, so it ends inside this hook.
            let worker = std::thread::Builder::new()
                .name("FasterSaving-lsmf".into())
                .spawn_scoped(scope, move || {
                    // SAFETY: only the worker accesses the arena and caller's pack slots until scope exit.
                    unsafe { pack(args.0 as *mut u8, args.1 as *mut u8, args.2 as *const u8) };
                });
            if worker.is_err() {
                return false;
            }
            LEVEL_WRITE.set(None);
            // SAFETY: the server alone writes the visitor; pack has no visitor argument.
            unsafe { write.characters() };
            true
        });
        if ran {
            // The scope joins before 3f97294 cleanup and the stock Entities write/error handling.
            return;
        }
    }
    // SAFETY: globals, unrelated serializers and fallback retain the original call.
    unsafe { pack(arena, out, root) };
}

pub(crate) const STEP2_SITE: (usize, usize) = (0x2b2_b61b, COLLECT_STEP2_FN);
pub(crate) const ITEM_PARENT_SITE: usize = 0x30b_c6dd;
pub(crate) const ITEM_PARENT_STOCK: [u8; 5] = [0xe9, 0x4e, 0x80, 0x54, 0];
pub(crate) const PREPASS_SITE: (usize, usize) = (0x2b2_6b54, 0x2b2_7680);
const PARENT_FILTER_FN: usize = 0x360_4730;

// The pass owns the world and filter. Handle collisions simply replace one cached answer.
#[derive(Clone, Copy)]
struct Parent {
    handle: u64,
    generation: u32,
    result: u8,
}

const EMPTY_PARENT: Parent = Parent {
    handle: 0,
    generation: 0,
    result: 0,
};
const SLOTS: usize = 1 << 15;
const SHIFT: u32 = u64::BITS - SLOTS.ilog2();
struct ParentCache {
    generation: u32,
    slots: Vec<Parent>,
}

thread_local! {
    /// World and filter of the running pass. `(0, 0)` takes them from the first check.
    static PASS: Cell<Option<(usize, usize)>> = const { Cell::new(None) };
    static PARENTS: RefCell<ParentCache> = const {
        RefCell::new(ParentCache { generation: 0, slots: Vec::new() })
    };
}

fn bump_parent_pass() {
    PARENTS.with_borrow_mut(|cache| {
        if cache.slots.is_empty() {
            cache.slots.resize(SLOTS, EMPTY_PARENT);
        }
        let next = cache.generation.wrapping_add(1);
        if next == 0 {
            cache.slots.fill(EMPTY_PARENT);
            cache.generation = 1;
        } else {
            cache.generation = next;
        }
    });
}

type PrepassFn = unsafe extern "system" fn(*mut u8, *mut u8, *mut u8) -> u8;

// The prepass item loop and the 361de20 callback evaluate the same parent predicate with one
// world and filter pointer; the pass is invalidated on exit.
unsafe extern "system" fn prepass_hook(rcx: *mut u8, rdx: *mut u8, r8: *mut u8) -> u8 {
    // SAFETY: verified `bg3_dx11.exe!0x2b27680`.
    let orig = unsafe { function!(GAME.load(Ordering::Acquire).wrapping_add(PREPASS_SITE.1) => PrepassFn) };
    // Saves that skip the request queue also stop a running repack here.
    repack::cancel();
    let previous = PASS.replace(Some((0, 0)));
    bump_parent_pass();
    // SAFETY: forwarding caller's exact arguments.
    let result = unsafe { orig(rcx, rdx, r8) };
    PASS.set(previous);
    bump_parent_pass();
    result
}

unsafe extern "system" fn step2_hook(world: *mut u8, filter: *mut u8, collector: *mut u8) {
    // SAFETY: 2b2d0e0 iterates item queries and inserts matching handles into collector.
    let step = unsafe { function!(GAME.load(Ordering::Acquire).wrapping_add(COLLECT_STEP2_FN) => Collect3Fn) };
    let previous = PASS.replace(Some((world as usize, filter as usize)));
    bump_parent_pass();
    // SAFETY: preserve item enumeration, filter calls, order and game hash table.
    unsafe { step(world, filter, collector) };
    PASS.set(previous);
    bump_parent_pass();
}

unsafe extern "system" fn parent_hook(world: *mut u8, parent: *const u64, filter: *mut u8, mode: u8) -> u8 {
    type ParentFn = unsafe extern "system" fn(*mut u8, *const u64, *mut u8, u8) -> u8;
    // SAFETY: original tail call to the parent predicate.
    let original = unsafe { function!(GAME.load(Ordering::Acquire).wrapping_add(PARENT_FILTER_FN) => ParentFn) };
    if mode != 1 || parent.is_null() {
        // SAFETY: unrelated calls retain the stock predicate.
        return unsafe { original(world, parent, filter, mode) };
    }
    let key = (world as usize, filter as usize);
    match PASS.get() {
        Some((0, 0)) => {
            bump_parent_pass();
            PASS.set(Some(key));
        }
        Some(active) if active == key => {}
        _ => {
            // SAFETY: unrelated calls retain the stock predicate.
            return unsafe { original(world, parent, filter, mode) };
        }
    }
    // SAFETY: the predicate follows this handle by value, not the address of the child component.
    let handle = unsafe { parent.read_unaligned() };
    let slot = handle.wrapping_mul(0x9e37_79b9_7f4a_7c15) >> SHIFT;
    let index = usize::try_from(slot).unwrap_or(0);
    let generation = PARENTS.with_borrow(|cache| cache.generation);
    if let Some(hit) = PARENTS.with_borrow(|cache| cache.slots.get(index).copied())
        && hit.generation == generation
        && hit.handle == handle
    {
        return hit.result;
    }
    // SAFETY: never hold a TLS borrow over the recursive call at 3604a69.
    let result = unsafe { original(world, parent, filter, mode) };
    PARENTS.with_borrow_mut(|cache| {
        let generation = cache.generation;
        if let Some(entry) = cache.slots.get_mut(index) {
            *entry = Parent {
                handle,
                generation,
                result,
            };
        }
    });
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parent_filter_reuses_handles_only_in_the_same_world_and_pass() {
        static CALLS: AtomicUsize = AtomicUsize::new(0);
        unsafe extern "system" fn original(_: *mut u8, _: *const u64, _: *mut u8, _: u8) -> u8 {
            u8::try_from(CALLS.fetch_add(1, Ordering::Relaxed)).unwrap_or(u8::MAX)
        }
        let base = (original as *const () as usize).wrapping_sub(PARENT_FILTER_FN);
        let previous = GAME.swap(base, Ordering::AcqRel);
        let mut world = 1_u8;
        let mut other = 2_u8;
        let mut filter = 3_u8;
        let key = 0x1234_5678_90ab_cdef_u64;
        let same = key;
        PASS.set(Some((&raw mut world as usize, &raw mut filter as usize)));
        bump_parent_pass();
        // SAFETY: local inputs live throughout; the stock destination is the test predicate above.
        unsafe {
            assert_eq!(parent_hook(&raw mut world, &raw const key, &raw mut filter, 1), 0);
            assert_eq!(parent_hook(&raw mut world, &raw const same, &raw mut filter, 1), 0);
            assert_eq!(parent_hook(&raw mut other, &raw const key, &raw mut filter, 1), 1);
            assert_eq!(parent_hook(&raw mut world, &raw const key, core::ptr::null_mut(), 1), 2);
            assert_eq!(parent_hook(&raw mut world, &raw const key, &raw mut filter, 0), 3);
            PASS.set(None);
            assert_eq!(parent_hook(&raw mut world, &raw const key, &raw mut filter, 1), 4);
            PASS.set(Some((0, 0)));
            bump_parent_pass();
            assert_eq!(parent_hook(&raw mut world, &raw const key, &raw mut filter, 1), 5);
            assert_eq!(PASS.get(), Some((&raw mut world as usize, &raw mut filter as usize)));
            assert_eq!(parent_hook(&raw mut world, &raw const same, &raw mut filter, 1), 5);
            bump_parent_pass();
            assert_eq!(parent_hook(&raw mut world, &raw const key, &raw mut filter, 1), 6);
            PASS.set(None);
        }
        GAME.store(previous, Ordering::Release);
    }
}
