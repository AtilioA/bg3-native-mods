//! Snapshot speedups: larger save arenas, level packing on a second thread and a cache of parent checks.
use crate::{
    function,
    game::{Each, call},
    membership,
    patch::{self, BytePatch, JUMP, Plan},
    repack, strided,
};
use core::{
    cell::{Cell, RefCell},
    sync::atomic::{AtomicUsize, Ordering},
};
use mod_core::address::CALL;

static GAME: AtomicUsize = AtomicUsize::new(0);
const COLLECT_ENTITIES_FN: Each<usize> = Each(0x2b2_b580, 0x2b2_b490);
const COLLECT_STEP2_FN: Each<usize> = Each(0x2b2_d0e0, 0x2b2_cff0);
type Collect3Fn = unsafe extern "system" fn(*mut u8, *mut u8, *mut u8);

/// `mov r8d, 0x4000` (16 KiB initial slab for the ECS snapshot `LinearAllocator`).
pub(crate) const ECS_SLAB_SITE: Each<usize> = Each(0x3f9_68f0, 0x3f9_9d10);
pub(crate) const ECS_SLAB_STOCK: [u8; 6] = [0x41, 0xb8, 0x00, 0x40, 0x00, 0x00];
const ECS_SLAB_32MIB: [u8; 6] = [0x41, 0xb8, 0x00, 0x00, 0x00, 0x02];

/// `mov edx, 0x8000` (32 KiB value-pool chunk unit in `SavegameVisitor` ctor `0x2a3d670`).
pub(crate) const VISITOR_VAL_CHUNK_SITE: Each<usize> = Each(0x2a3_d6fe, 0x2a3_d60e);
pub(crate) const VISITOR_VAL_CHUNK_STOCK: [u8; 5] = [0xba, 0x00, 0x80, 0x00, 0x00];
const VISITOR_VAL_CHUNK_256KIB: [u8; 5] = [0xba, 0x00, 0x00, 0x04, 0x00];

pub(crate) const LEVEL_PAIR_SITE: Each<usize> = Each(0x2b2_8581, 0x2b2_8491);
pub(crate) const LEVEL_PAIR_STOCK: Each<[u8; 17]> = Each(
    [
        0xe8, 0xfa, 0x2f, 0x00, 0x00, 0x48, 0x8b, 0xd7, 0x48, 0x8b, 0x4e, 0x20, 0xe8, 0xee, 0x87, 0x55, 0x00,
    ],
    [
        0xe8, 0xfa, 0x2f, 0x00, 0x00, 0x48, 0x8b, 0xd7, 0x48, 0x8b, 0x4e, 0x20, 0xe8, 0x3e, 0x87, 0x55, 0x00,
    ],
);
pub(crate) const LSMF_PACK_SITE: Each<(usize, usize)> = Each((0x3f9_728f, 0x40e_1d70), (0x3f9_a6af, 0x411_8270));
const CHARS_ITEMS_FN: Each<usize> = Each(0x308_0d80, 0x308_0be0);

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
        let addr = GAME.load(Ordering::Acquire).wrapping_add(CHARS_ITEMS_FN.get());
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
            at: base.wrapping_add(ECS_SLAB_SITE.get()),
            expected: &ECS_SLAB_STOCK,
            replacement: &ECS_SLAB_32MIB,
        },
        BytePatch {
            at: base.wrapping_add(VISITOR_VAL_CHUNK_SITE.get()),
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
                (STEP2_SITE.get().0, STEP2_SITE.get().1, step2_hook as *const ()),
                (PREPASS_SITE.get().0, PREPASS_SITE.get().1, prepass_hook as *const ()),
            ],
            (
                ITEM_PARENT_SITE.get(),
                &ITEM_PARENT_STOCK.get(),
                parent_hook as *const (),
                JUMP,
            ),
        );
        plan.check("parent cache", result);
        // The level hook replaces both calls, so it needs the pack hook.
        let result = install_group(
            plan,
            base,
            &[(LSMF_PACK_SITE.get().0, LSMF_PACK_SITE.get().1, pack_hook as *const ())],
            (
                LEVEL_PAIR_SITE.get(),
                &LEVEL_PAIR_STOCK.get(),
                level_hook as *const (),
                CALL,
            ),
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
    let collect =
        unsafe { function!(GAME.load(Ordering::Acquire).wrapping_add(COLLECT_ENTITIES_FN.get()) => CollectFn) };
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
    let pack = unsafe { function!(GAME.load(Ordering::Acquire).wrapping_add(LSMF_PACK_SITE.get().1) => PackFn) };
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

pub(crate) const STEP2_SITE: Each<(usize, usize)> = call(0x2b2_b61b, 0x2b2_b52b, COLLECT_STEP2_FN);
pub(crate) const ITEM_PARENT_SITE: Each<usize> = Each(0x30b_c6dd, 0x30b_c64d);
pub(crate) const ITEM_PARENT_STOCK: Each<[u8; 5]> =
    Each([0xe9, 0x4e, 0x80, 0x54, 0x00], [0xe9, 0x0e, 0x80, 0x54, 0x00]);
pub(crate) const PREPASS_SITE: Each<(usize, usize)> = Each((0x2b2_6b54, 0x2b2_7680), (0x2b2_6a64, 0x2b2_7590));
const PARENT_FILTER_FN: Each<usize> = Each(0x360_4730, 0x360_4660);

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
    let orig = unsafe { function!(GAME.load(Ordering::Acquire).wrapping_add(PREPASS_SITE.get().1) => PrepassFn) };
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
    let step = unsafe { function!(GAME.load(Ordering::Acquire).wrapping_add(COLLECT_STEP2_FN.get()) => Collect3Fn) };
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
    let original = unsafe { function!(GAME.load(Ordering::Acquire).wrapping_add(PARENT_FILTER_FN.get()) => ParentFn) };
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
#[allow(clippy::arithmetic_side_effects, reason = "an overflow should fail the test")]
mod tests {
    use super::*;
    use std::sync::{Barrier, Mutex, OnceLock};

    static ONE: Mutex<()> = Mutex::new(());
    static ORDER: Mutex<Vec<&str>> = Mutex::new(Vec::new());
    /// Set while the pack and the characters must run at the same time.
    static TOGETHER: Mutex<Option<&'static Barrier>> = Mutex::new(None);

    fn meet() {
        let barrier = *TOGETHER.lock().unwrap();
        if let Some(barrier) = barrier {
            barrier.wait();
        }
    }

    fn note(what: &'static str) {
        ORDER.lock().unwrap().push(what);
    }

    unsafe extern "system" fn game_pack(_: *mut u8, out: *mut u8, root: *const u8) {
        meet();
        // SAFETY: the test passes both.
        unsafe { out.write(*root) };
        note("pack");
    }

    unsafe extern "system" fn game_characters(components: *mut u8, visitor: *mut u8) {
        meet();
        assert!(!components.is_null() && !visitor.is_null());
        note("characters");
    }

    /// Packs the arena in `level`, if there is one.
    unsafe extern "system" fn game_collect(_: *mut u8, _: *mut u8, level: *mut u8, filter: *mut u8, _: *mut u8) {
        if !level.is_null() {
            // SAFETY: the test passes the output as the filter.
            unsafe { pack_hook(level, filter, &raw const *b"x".first().unwrap()) };
        }
        note("collected");
    }

    thread_local! {
        static CHECKS: Cell<u32> = const { Cell::new(0) };
        static ANSWER: Cell<u8> = const { Cell::new(0) };
    }

    unsafe extern "system" fn game_parent(_: *mut u8, _: *const u64, _: *mut u8, _: u8) -> u8 {
        CHECKS.set(CHECKS.get() + 1);
        ANSWER.get()
    }

    /// Both passes ask for the same parent twice, for another one, in another world and in another mode.
    unsafe extern "system" fn game_step(world: *mut u8, filter: *mut u8, _: *mut u8) {
        let other = ptr(0x99);
        // Another parent in the same place of the cache.
        let place = |handle: u64| handle.wrapping_mul(0x9e37_79b9_7f4a_7c15) >> SHIFT;
        let twin = (3..u64::MAX).find(|&handle| place(handle) == place(1)).unwrap();
        // SAFETY: the stand-in uses no pointer but the handle.
        unsafe {
            for (world, handle, mode, runs) in [
                (world, 1_u64, 1, 1),
                (world, 1, 1, 0),
                (world, 2, 1, 1),
                (world, 1, 1, 0),
                (world, twin, 1, 1),
                (world, 1, 1, 1),
                (other, 1, 1, 1),
                (world, 1, 0, 1),
            ] {
                CHECKS.set(0);
                assert_eq!(parent_hook(world, &raw const handle, filter, mode), ANSWER.get());
                assert_eq!(CHECKS.get(), runs, "{world:?} {handle} {mode}");
            }
            CHECKS.set(0);
            parent_hook(world, &1, ptr(0), 1);
            assert_eq!(CHECKS.get(), 1, "another filter");
        }
    }

    unsafe extern "system" fn game_prepass(world: *mut u8, filter: *mut u8, _: *mut u8) -> u8 {
        // SAFETY: as above.
        unsafe { game_step(world, filter, ptr(0)) };
        5
    }

    fn ptr(address: usize) -> *mut u8 {
        core::ptr::without_provenance_mut(address)
    }

    fn game() {
        static MAPPED: OnceLock<()> = OnceLock::new();
        MAPPED.get_or_init(|| {
            let base = crate::fake_game::map(
                0x65b_6000,
                &[
                    (COLLECT_ENTITIES_FN.get(), game_collect as *const () as usize),
                    (CHARS_ITEMS_FN.get(), game_characters as *const () as usize),
                    (LSMF_PACK_SITE.get().1, game_pack as *const () as usize),
                    (COLLECT_STEP2_FN.get(), game_step as *const () as usize),
                    (PREPASS_SITE.get().1, game_prepass as *const () as usize),
                    (PARENT_FILTER_FN.get(), game_parent as *const () as usize),
                ],
            );
            GAME.store(base, Ordering::Release);
        });
    }

    #[test]
    fn level_pack_and_characters_each_run_once() {
        let _one = ONE.lock();
        game();
        let run = |entities: i32, own: bool, packs: bool| {
            let mut arena = [0_u8; 0xa8];
            arena[0xa4..].copy_from_slice(&entities.to_le_bytes());
            let mut other = arena;
            let mut components = [0_usize; 5];
            components[4] = arena.as_mut_ptr() as usize;
            let mut serializer = [0_usize; 6];
            serializer[5] = components.as_ptr() as usize;
            let mut manager = [0_usize; 5];
            manager[3] = serializer.as_ptr() as usize;
            manager[4] = components.as_ptr() as usize;
            let level = match (packs, own) {
                (false, _) => ptr(0),
                (true, true) => arena.as_mut_ptr(),
                (true, false) => other.as_mut_ptr(),
            };
            let mut out = 0_u8;
            // SAFETY: laid out like the game's manager, which outlives the call.
            unsafe { level_hook(manager.as_mut_ptr().cast(), ptr(0), level, &raw mut out, ptr(1)) };
            assert!(LEVEL_WRITE.get().is_none());
            assert_eq!(out, if packs { b'x' } else { 0 });
            core::mem::take(&mut *ORDER.lock().unwrap())
        };
        let stock = ["pack", "collected", "characters"];
        assert_eq!(run(127, true, true), stock, "too small for a second thread");
        assert_eq!(run(128, false, true), stock, "another arena");
        assert_eq!(run(128, true, false), ["collected", "characters"]);
        *TOGETHER.lock().unwrap() = Some(Box::leak(Box::new(Barrier::new(2))));
        let mut order = run(128, true, true);
        *TOGETHER.lock().unwrap() = None;
        assert_eq!(order.pop(), Some("collected"), "both must end before the game goes on");
        order.sort_unstable();
        assert_eq!(order, ["characters", "pack"]);
    }

    #[test]
    fn parents_are_checked_once_per_pass() {
        let _one = repack::ONE_SAVE.lock();
        game();
        // The answer changes between passes, so a kept one would show.
        for answer in [1, 0, 1] {
            ANSWER.set(answer);
            // SAFETY: the stand-ins use no pointer.
            unsafe {
                step2_hook(ptr(0x10), ptr(0x20), ptr(0));
                ANSWER.set(1 - answer);
                assert_eq!(prepass_hook(ptr(0x10), ptr(0x20), ptr(0)), 5);
            }
            assert!(PASS.get().is_none());
            CHECKS.set(0);
            let handle = 1_u64;
            // SAFETY: as above. Outside a pass, the game answers every time.
            unsafe {
                parent_hook(ptr(0x10), &raw const handle, ptr(0x20), 1);
                parent_hook(ptr(0x10), &raw const handle, ptr(0x20), 1);
            }
            assert_eq!(CHECKS.get(), 2);
        }
    }

    #[test]
    fn an_old_answer_is_gone_when_the_pass_counter_wraps() {
        PARENTS.with_borrow_mut(|cache| {
            cache.slots = vec![EMPTY_PARENT; SLOTS];
            cache.generation = u32::MAX;
            cache.slots[0].generation = 1;
        });
        bump_parent_pass();
        PARENTS.with_borrow(|cache| {
            assert_eq!((cache.generation, cache.slots[0].generation), (1, 0));
        });
    }
}
