//! Transposed ECS clone membership scan for `0x2a3bb71 -> 0x3f96f80`.
//!
//! Resolves each handle in the clone span once, groups ordinals by archetype, and fills the
//! native `ls::BitSet` right after `0x411a3e0` before resuming at each verified serializer's
//! own `je L_popcnt` continuation target. Unverified serializers and edge cases fall back to stock.

use core::{
    cell::RefCell,
    mem::offset_of,
    ptr,
    sync::atomic::{AtomicUsize, Ordering},
};
use std::collections::HashMap;

use mod_core::address::{call_target, chunk_count};
use mod_core::membership_table::{KIND_ORDINARY, KIND_OVERRIDE, KIND_SPARSE, SERIALIZERS, SerializerEntry};

use crate::function;
use crate::game::Each;
use crate::patch::{self, BytePatch, Plan};

/// Sole caller of `0x3f96f80` (`ecs_clone`).
const CLONE_CALL_SITE: Each<usize> = Each(0x2a3_bb71, 0x2a3_ba81);
const CLONE_FN: Each<usize> = Each(0x3f9_6f80, 0x3f9_a3a0);

/// Native `ls::BitSet::Resize` (`0x411a3e0`), 14-byte position-independent prologue.
const BITSET_RESIZE_FN: Each<usize> = Each(0x411_a3e0, 0x415_0880);
const BITSET_RESIZE_PROLOGUE: [u8; 14] = [
    0x40, 0x53, // push rbx
    0x57, // push rdi
    0x41, 0x56, // push r14
    0x48, 0x83, 0xec, 0x20, // sub rsp, 0x20
    0x8b, 0xfa, // mov edi, edx
    0x48, 0x8b, 0xd9, // mov rbx, rcx
];

/// Native ECS lookup helpers invoked by the transposed path.
const ENTITY_LOOKUP_FN: Each<usize> = Each(0x400_9d30, 0x400_d150);
const OVERRIDE_LOOKUP_FN: Each<usize> = Each(0x400_cc70, 0x401_0090);
const SPARSE_MAP_LOOKUP_FN: Each<usize> = Each(0x05e_14f0, 0x5e_2460);
const SPARSE_SET_CONTAINS_FN: Each<usize> = Each(0x078_3b30, 0x78_4bd0);

/// How far the serializers and the component IDs moved from the addresses in `SERIALIZERS`, the same for all 513.
const SERIALIZER_SHIFT: Each<isize> = Each(0, -0xf0);
const COMPONENT_SHIFT: Each<usize> = Each(0, 0x28_97b0);

/// Shared vtable slots for the 513 verified component serializers.
const SERIALIZER_DTOR_RVA: Each<usize> = Each(0x268_e020, 0x268_df30);
const SERIALIZER_CLEANUP_RVA: Each<usize> = Each(0x252_c5c0, 0x252_c4d0);

/// Override-map layout inside `override_mgr`: two layer tables of `0x880` `0x80`-byte maps.
const OVERRIDE_LAYER1_MASK_OFF: usize = 0x120;
const OVERRIDE_LAYER0_TABLE_OFF: usize = 0x110;
const OVERRIDE_LAYER1_TABLE_OFF: usize = 0x230;
const OVERRIDE_MAP_STRIDE: usize = 0x80;
/// Map hash entry count at `+0x2c`; chunked key array `+0x18`/`+0x24`, value array `+0x38`/`+0x40`.
const MAP_COUNT_OFF: usize = 0x2c;
const MAP_KEY_CHUNKS_OFF: usize = 0x18;
const MAP_KEY_SHIFT_OFF: usize = 0x24;
const MAP_VALUE_CHUNKS_OFF: usize = 0x38;
const MAP_VALUE_SHIFT_OFF: usize = 0x40;
const MAP_VALUE_STRIDE: usize = 16;
/// Upper bound for chunk shifts seen in game maps; larger values fall back to the native lookup.
const MAP_MAX_SHIFT: u32 = 24;
/// Sparse hash-set bucket count at `+0x8`; buckets `+0x0`, next links `+0x10`, keys `+0x20`.
const SPARSE_SET_BUCKETS_OFF: usize = 0x00;
const SPARSE_SET_BUCKET_COUNT_OFF: usize = 0x08;
const SPARSE_SET_NEXT_OFF: usize = 0x10;
const SPARSE_SET_KEYS_OFF: usize = 0x20;

/// Maximum component bit index covered by archetype bitmasks (`0x880 = 2176`, `< 36 * 64`).
const MAX_COMPONENT_BIT: usize = 0x880;
/// Invalid/sentinel handle value rejected by stock (`0xffc0_0000_0000_0000`).
const SENTINEL_HANDLE: u64 = 0xffc0_0000_0000_0000;

static GAME: AtomicUsize = AtomicUsize::new(0);
static RESIZE_TRAMPOLINE: AtomicUsize = AtomicUsize::new(0);

/// Native `ls::BitSet` (`0x10` bytes): inline `u64` when `cap <= 64`, heap `*mut u64` otherwise.
#[repr(C)]
struct NativeBitSet {
    data: usize,
    count: i32,
    cap: i32,
}

/// Contiguous `[begin, end)` entity handle span passed to `0x2a3b9d0`.
#[repr(C)]
struct HandleSpan {
    begin: *const u64,
    end: *const u64,
}

const _: () = {
    assert!(size_of::<NativeBitSet>() == 0x10 && align_of::<NativeBitSet>() == 8);
    assert!(offset_of!(NativeBitSet, data) == 0);
    assert!(offset_of!(NativeBitSet, count) == 8);
    assert!(offset_of!(NativeBitSet, cap) == 0x0c);
    assert!(size_of::<HandleSpan>() == 16 && align_of::<HandleSpan>() == 8);
    assert!(offset_of!(HandleSpan, end) == 8);
};

type CloneFn = unsafe extern "system" fn(*mut u8, *mut u8, *const HandleSpan, *const u8) -> u8;
type BitSetResizeFn = unsafe extern "system" fn(*mut NativeBitSet, i32);
type EntityLookupFn = unsafe extern "system" fn(*const u8, u64) -> *const u16;
type OverrideLookupFn = unsafe extern "system" fn(*const u8, u64, u16) -> *const usize;
type SparseMapLookupFn = unsafe extern "system" fn(*const u8, *const u16) -> i32;
type SparseSetContainsFn = unsafe extern "system" fn(*const u8, *const u64) -> u8;

#[inline]
const fn is_valid_handle_format(handle: u64) -> bool {
    (handle >> 54) <= 0x40 && handle != SENTINEL_HANDLE
}

/// One unique archetype seen in the current clone span and its contiguous slice in `ordinals`.
#[derive(Clone, Copy)]
struct ArchetypeGroup {
    archetype: usize,
    start: u32,
    len: u32,
    mask_start: usize,
    mask_len: usize,
}

/// One output word and the bit mask contributed by a single archetype group.
#[derive(Clone, Copy)]
struct WordMask {
    word: u32,
    bits: u64,
}

/// Reusable transposed index grouping live span ordinals by archetype.
#[derive(Default)]
struct TransposeIndex {
    active: bool,
    override_mgr: usize,
    handles: Vec<u64>,
    groups: Vec<ArchetypeGroup>,
    ordinals: Vec<u32>,
    arch_map: HashMap<usize, u32>,
    entity_arch: Vec<u32>,
    counts: Vec<u32>,
    group_masks: Vec<WordMask>,
    index_built: bool,
    index_slots: Vec<u32>,
    index_next: Vec<u32>,
    index_mask: usize,
}

impl TransposeIndex {
    fn clear(&mut self) {
        self.active = false;
        self.override_mgr = 0;
        self.handles.clear();
        self.groups.clear();
        self.ordinals.clear();
        self.arch_map.clear();
        self.entity_arch.clear();
        self.counts.clear();
        self.group_masks.clear();
        self.index_built = false;
        self.index_slots.clear();
        self.index_next.clear();
        self.index_mask = 0;
    }

    /// Resolves every handle once and groups live ordinals by archetype via O(N) counting sort.
    fn build(&mut self, handles: &[u64], override_mgr: usize, mut resolve: impl FnMut(u64) -> Option<usize>) {
        self.clear();
        self.override_mgr = override_mgr;
        self.handles.extend_from_slice(handles);
        self.entity_arch.reserve(handles.len());

        let mut live_total = 0_usize;
        for &handle in handles {
            let group_id = if let Some(arch) = resolve(handle) {
                let id = if let Some(&existing) = self.arch_map.get(&arch) {
                    existing
                } else {
                    let Ok(next_id) = u32::try_from(self.counts.len()) else {
                        self.clear();
                        return;
                    };
                    self.arch_map.insert(arch, next_id);
                    self.counts.push(0);
                    self.groups.push(ArchetypeGroup {
                        archetype: arch,
                        start: 0,
                        len: 0,
                        mask_start: 0,
                        mask_len: 0,
                    });
                    next_id
                };
                if let Some(slot) = self.counts.get_mut(id as usize) {
                    *slot = slot.wrapping_add(1);
                }
                live_total = live_total.wrapping_add(1);
                id
            } else {
                u32::MAX
            };
            self.entity_arch.push(group_id);
        }

        // Prefix sum group starts and reuse `counts` as write cursors for the scatter pass.
        let mut offset = 0_u32;
        for (group, cursor) in self.groups.iter_mut().zip(self.counts.iter_mut()) {
            let len = *cursor;
            group.start = offset;
            group.len = len;
            *cursor = offset;
            offset = offset.wrapping_add(len);
        }

        self.ordinals.resize(live_total, 0);
        for (ord, &group_id) in self.entity_arch.iter().enumerate() {
            if group_id == u32::MAX {
                continue;
            }
            if let Some(cursor) = self.counts.get_mut(group_id as usize) {
                let dst = *cursor as usize;
                *cursor = cursor.wrapping_add(1);
                if let (Some(slot), Ok(ord_u32)) = (self.ordinals.get_mut(dst), u32::try_from(ord)) {
                    *slot = ord_u32;
                }
            }
        }
        // Precompute each group's output word masks once so every serializer ORs words instead of bits.
        self.group_masks.clear();
        for group in &mut self.groups {
            let start = group.start as usize;
            let end = start.wrapping_add(group.len as usize);
            let Some(slice) = self.ordinals.get(start..end) else {
                group.mask_start = 0;
                group.mask_len = 0;
                continue;
            };
            let mask_start = self.group_masks.len();
            let mut current_word = u32::MAX;
            let mut bits = 0_u64;
            for &ord in slice {
                let word = ord >> 6;
                let bit = 1_u64 << (ord & 63);
                if word == current_word {
                    bits |= bit;
                } else {
                    if current_word != u32::MAX {
                        self.group_masks.push(WordMask {
                            word: current_word,
                            bits,
                        });
                    }
                    current_word = word;
                    bits = bit;
                }
            }
            if current_word != u32::MAX {
                self.group_masks.push(WordMask {
                    word: current_word,
                    bits,
                });
            }
            group.mask_start = mask_start;
            group.mask_len = self.group_masks.len().wrapping_sub(mask_start);
        }
        self.active = true;
    }

    fn fill_ordinary(&self, words: &mut [u64], has_bit: impl Fn(usize) -> bool) {
        for group in &self.groups {
            if !has_bit(group.archetype) {
                continue;
            }
            let end = group.mask_start.wrapping_add(group.mask_len);
            let Some(masks) = self.group_masks.get(group.mask_start..end) else {
                continue;
            };
            for mask in masks {
                if let Some(word) = words.get_mut(mask.word as usize) {
                    *word |= mask.bits;
                }
            }
        }
    }

    fn fill_override(
        &self,
        words: &mut [u64],
        has_bit: impl Fn(usize) -> bool,
        mut lookup_override: impl FnMut(u64) -> Option<bool>,
    ) {
        self.fill_ordinary(words, has_bit);
        for (ord, &handle) in self.handles.iter().enumerate() {
            if !is_valid_handle_format(handle) {
                continue;
            }
            match lookup_override(handle) {
                Some(true) => set_bit(words, ord),
                // Null override values explicitly remove an archetype-present component.
                Some(false) => clear_bit(words, ord),
                None => {}
            }
        }
    }

    /// Open-addressed table from handle to its first ordinal. `index_next` links duplicates.
    fn ensure_index(&mut self) {
        if self.index_built {
            return;
        }
        let slots = self.handles.len().next_power_of_two().wrapping_mul(2);
        self.index_slots.resize(slots, u32::MAX);
        self.index_next.resize(self.handles.len(), u32::MAX);
        self.index_mask = slots.wrapping_sub(1);
        for (ord, &handle) in (0_u32..).zip(&self.handles) {
            let slot = self.index_slot(handle);
            // At least half of the slots are free, so `index_slot` always finds one.
            if let (Some(head), Some(next)) = (self.index_slots.get_mut(slot), self.index_next.get_mut(ord as usize)) {
                *next = core::mem::replace(head, ord);
            }
        }
        self.index_built = true;
    }

    /// The slot that holds `handle`, or the free slot where it belongs.
    fn index_slot(&self, handle: u64) -> usize {
        #[expect(clippy::cast_possible_truncation, reason = "the DLL is x64 only")]
        let mut slot = mix_handle(handle) as usize & self.index_mask;
        while let Some(&head) = self.index_slots.get(slot)
            && head != u32::MAX
            && self.handles.get(head as usize) != Some(&handle)
        {
            slot = slot.wrapping_add(1) & self.index_mask;
        }
        slot
    }

    fn for_each_ordinal(&self, handle: u64, mut visit: impl FnMut(usize)) {
        let mut ord = self.index_slots.get(self.index_slot(handle)).copied();
        while let Some(found) = ord.filter(|&ord| ord != u32::MAX) {
            visit(found as usize);
            ord = self.index_next.get(found as usize).copied();
        }
    }

    unsafe fn apply_override_map(&self, map: OverrideMap, words: &mut [u64]) {
        for index in 0..map.count {
            // SAFETY: `OverrideMap::view` validated count, shifts and every used chunk pointer.
            let (handle, present) = unsafe { map.entry(index) };
            if !is_valid_handle_format(handle) {
                continue;
            }
            self.for_each_ordinal(handle, |ord| {
                if present {
                    set_bit(words, ord);
                } else {
                    clear_bit(words, ord);
                }
            });
        }
    }

    fn fill_sparse(
        &mut self,
        words: &mut [u64],
        mut sparse_lookup_arch: impl FnMut(usize) -> Option<usize>,
        mut sparse_contains: impl FnMut(usize, u64) -> bool,
    ) {
        let group_count = self.groups.len();
        for group_index in 0..group_count {
            let Some(&group) = self.groups.get(group_index) else {
                continue;
            };
            let Some(sparse_set) = sparse_lookup_arch(group.archetype) else {
                continue;
            };
            // SAFETY: `sparse_lookup_arch` returned a live `GameHashSet64` pointer.
            let bucket_count = unsafe {
                (sparse_set as *const u8)
                    .add(SPARSE_SET_BUCKET_COUNT_OFF)
                    .cast::<i32>()
                    .read_unaligned()
            };
            if bucket_count <= 0 {
                continue;
            }
            let bucket_count = bucket_count.cast_unsigned() as usize;
            let group_len = group.len as usize;
            let Ok(group_id) = u32::try_from(group_index) else {
                continue;
            };
            if bucket_count <= group_len.saturating_mul(2) {
                self.ensure_index();
                // SAFETY: the index was built for this span and `sparse_set` is live.
                unsafe { self.fill_sparse_set(words, sparse_set, group_id) };
                continue;
            }
            let start = group.start as usize;
            let end = start.wrapping_add(group_len);
            let Some(slice) = self.ordinals.get(start..end) else {
                continue;
            };
            for &ord in slice {
                if let Some(&handle) = self.handles.get(ord as usize)
                    && sparse_contains(sparse_set, handle)
                {
                    set_bit(words, ord as usize);
                }
            }
        }
    }

    unsafe fn fill_sparse_set(&self, words: &mut [u64], sparse_set: usize, group_index: u32) {
        let set = sparse_set as *const u8;
        // SAFETY: `sparse_set` is a live `GameHashSet64` and bucket_count was already checked positive.
        let bucket_count =
            unsafe { set.add(SPARSE_SET_BUCKET_COUNT_OFF).cast::<i32>().read_unaligned() }.cast_unsigned() as usize;
        // SAFETY: `GameHashSet64` stores its bucket, next and key arrays at these offsets.
        let (buckets, keys, next) = unsafe {
            (
                set.add(SPARSE_SET_BUCKETS_OFF).cast::<*const i32>().read_unaligned(),
                set.add(SPARSE_SET_KEYS_OFF).cast::<*const u64>().read_unaligned(),
                set.add(SPARSE_SET_NEXT_OFF).cast::<*const i32>().read_unaligned(),
            )
        };
        if buckets.is_null() || keys.is_null() || next.is_null() {
            return;
        }
        for bucket in 0..bucket_count {
            // SAFETY: `bucket < bucket_count` indexes the bucket array of this set.
            let mut entry = unsafe { buckets.add(bucket).read_unaligned() };
            while entry >= 0 {
                let index = entry.cast_unsigned() as usize;
                // SAFETY: non-negative chain indices address entries owned by this set.
                let key = unsafe { keys.add(index).read_unaligned() };
                self.for_each_ordinal(key, |ord| {
                    if self.entity_arch.get(ord).copied() == Some(group_index) {
                        set_bit(words, ord);
                    }
                });
                // SAFETY: `index` came from this set's chain.
                entry = unsafe { next.add(index).read_unaligned() };
            }
        }
    }
}

/// Returns the initialized override map and entry count for one layer when its mask bit and map are set.
unsafe fn active_override_map(
    ov_mgr: *const u8,
    table_off: usize,
    mask_off: usize,
    comp_bit: usize,
    comp_word: usize,
    comp_mask: u64,
) -> Option<(*const u8, usize)> {
    let word_off = comp_word << 3;
    // SAFETY: layer mask words live at `override_mgr + 0` and `+0x120`; `comp_word < 34`.
    let layer_bits = unsafe {
        ov_mgr
            .add(mask_off.wrapping_add(word_off))
            .cast::<u64>()
            .read_unaligned()
    };
    if layer_bits & comp_mask == 0 {
        return None;
    }
    // SAFETY: `override_mgr` stores the two layer map-table pointers at `+0x110` and `+0x230`.
    let table = unsafe { ov_mgr.add(table_off).cast::<*const u8>().read_unaligned() };
    if table.is_null() {
        return None;
    }
    // SAFETY: each table has `0x880` maps of `0x80` bytes; `comp_bit < 0x880`.
    let map = unsafe { table.add(comp_bit.wrapping_mul(OVERRIDE_MAP_STRIDE)) };
    // SAFETY: map entry count lives at `+0x2c` of the initialized map.
    let count = unsafe { map.add(MAP_COUNT_OFF).cast::<i32>().read_unaligned() };
    let count = usize::try_from(count).ok()?;
    (count != 0).then_some((map, count))
}

/// Validated view of one override-layer hash map entry array.
#[derive(Clone, Copy)]
struct OverrideMap {
    key_chunks: *const *const u8,
    value_chunks: *const *const u8,
    key_shift: u32,
    value_shift: u32,
    key_mask: usize,
    value_mask: usize,
    count: usize,
}

impl OverrideMap {
    unsafe fn view(map: *const u8) -> Option<Self> {
        if map.is_null() {
            return None;
        }
        // SAFETY: `map` is an initialized `0x80`-byte override map inside `override_mgr`.
        let (count, key_shift, value_shift, key_chunks, value_chunks) = unsafe {
            (
                map.add(MAP_COUNT_OFF).cast::<i32>().read_unaligned(),
                map.add(MAP_KEY_SHIFT_OFF).cast::<u16>().read_unaligned(),
                map.add(MAP_VALUE_SHIFT_OFF).cast::<u16>().read_unaligned(),
                map.add(MAP_KEY_CHUNKS_OFF).cast::<*const *const u8>().read_unaligned(),
                map.add(MAP_VALUE_CHUNKS_OFF)
                    .cast::<*const *const u8>()
                    .read_unaligned(),
            )
        };
        let count = usize::try_from(count).ok()?;
        if count == 0 || key_chunks.is_null() || value_chunks.is_null() {
            return None;
        }
        let key_shift = u32::from(key_shift);
        let value_shift = u32::from(value_shift);
        if key_shift > MAP_MAX_SHIFT || value_shift > MAP_MAX_SHIFT {
            return None;
        }
        let key_mask = 1_usize.checked_shl(key_shift)?.wrapping_sub(1);
        let value_mask = 1_usize.checked_shl(value_shift)?.wrapping_sub(1);
        let key_chunk_count = chunk_count(count, key_shift)?;
        let value_chunk_count = chunk_count(count, value_shift)?;
        for chunk in 0..key_chunk_count {
            // SAFETY: `chunk` stays within the chunk-pointer array backing this map.
            if unsafe { key_chunks.add(chunk).read_unaligned() }.is_null() {
                return None;
            }
        }
        for chunk in 0..value_chunk_count {
            // SAFETY: `chunk` stays within the chunk-pointer array backing this map.
            if unsafe { value_chunks.add(chunk).read_unaligned() }.is_null() {
                return None;
            }
        }
        Some(Self {
            key_chunks,
            value_chunks,
            key_shift,
            value_shift,
            key_mask,
            value_mask,
            count,
        })
    }

    unsafe fn entry(&self, index: usize) -> (u64, bool) {
        let key_chunk_index = index >> self.key_shift;
        let key_offset = index & self.key_mask;
        let value_chunk_index = index >> self.value_shift;
        let value_offset = index & self.value_mask;
        // SAFETY: `view` validated all chunk pointers for `0..count`.
        unsafe {
            let key_chunk = self.key_chunks.add(key_chunk_index).read_unaligned();
            let value_chunk = self.value_chunks.add(value_chunk_index).read_unaligned();
            (
                key_chunk.add(key_offset.wrapping_mul(8)).cast::<u64>().read_unaligned(),
                value_chunk
                    .add(value_offset.wrapping_mul(MAP_VALUE_STRIDE))
                    .cast::<u64>()
                    .read_unaligned()
                    != 0,
            )
        }
    }
}

#[inline]
fn mix_handle(handle: u64) -> u64 {
    let mut x = handle.wrapping_mul(0x9e37_79b9_7f4a_7c15);
    x ^= x >> 32;
    x = x.wrapping_mul(0xbf58_476d_1ce4_e5b9);
    x ^ (x >> 27)
}

#[inline]
fn set_bit(words: &mut [u64], bit: usize) {
    if let Some(word) = words.get_mut(bit >> 6) {
        *word |= 1_u64 << (bit & 63);
    }
}

#[inline]
fn clear_bit(words: &mut [u64], bit: usize) {
    if let Some(word) = words.get_mut(bit >> 6) {
        *word &= !(1_u64 << (bit & 63));
    }
}

thread_local! {
    static TRANSPOSE: RefCell<TransposeIndex> = RefCell::new(TransposeIndex::default());
}

/// Target of a `je rel8` (`0x74`) or `je rel32` (`0x0f 0x84`) at `at`.
fn je_target(at: usize, code: [u8; 6]) -> Option<usize> {
    let (len, disp) = match code {
        [0x74, disp, ..] => (2, i32::from(disp.cast_signed())),
        [0x0f, 0x84, disp @ ..] => (6, i32::from_le_bytes(disp)),
        _ => return None,
    };
    at.checked_add(len)?.checked_add_signed(isize::try_from(disp).ok()?)
}

/// An absolute jump over the 14-byte prologue, which the trampoline repeats before it resumes the original.
fn detour_resize(target: usize) -> Result<Vec<u8>, patch::Error> {
    let resume = target.wrapping_add(BITSET_RESIZE_PROLOGUE.len()).to_le_bytes();
    let trampoline = [BITSET_RESIZE_PROLOGUE.as_slice(), &patch::ABS_JUMP, &resume].concat();
    RESIZE_TRAMPOLINE.store(patch::executable(target, &trampoline)?, Ordering::Release);
    let hook = (bitset_resize_entry as *const () as usize).to_le_bytes();
    Ok([patch::ABS_JUMP.as_slice(), &hook].concat())
}

/// Verifies all 513 serializer sites and plans the clone + bitset-resize hooks.
pub(crate) unsafe fn install(plan: &mut Plan, base: usize) -> Result<(), patch::Error> {
    GAME.store(base, Ordering::Release);
    // Verify the 4 native lookup helpers' entry bytes before trusting their ABIs.
    for (rva, expected) in [
        (ENTITY_LOOKUP_FN.get(), &[0x4c, 0x8b, 0xda, 0x49, 0xc1, 0xeb, 0x36][..]),
        (OVERRIDE_LOOKUP_FN.get(), &[0x48, 0x89, 0x5c, 0x24, 0x18][..]),
        (
            SPARSE_MAP_LOOKUP_FN.get(),
            &[0x44, 0x8b, 0x51, 0x08, 0x4c, 0x8b, 0xc1][..],
        ),
        (
            SPARSE_SET_CONTAINS_FN.get(),
            &[0x48, 0x63, 0x41, 0x08, 0x4c, 0x8b, 0xc1][..],
        ),
    ] {
        let at = base.wrapping_add(rva);
        // SAFETY: `at` lies in `.text` of the verified PE image.
        if unsafe { core::slice::from_raw_parts(at as *const u8, expected.len()) } != expected {
            return Err(patch::Error::UnexpectedCode(at));
        }
    }

    // Verify all 513 serializer call-resize sites and `je L_popcnt` continuations.
    let mut prev_ret = 0_u32;
    let serializers = base.wrapping_add_signed(SERIALIZER_SHIFT.get());
    let resize_addr = base.wrapping_add(BITSET_RESIZE_FN.get());
    for entry in &SERIALIZERS {
        if entry.ret_rva <= prev_ret {
            return Err(patch::Error::UnexpectedCode(base.wrapping_add(entry.ret_rva as usize)));
        }
        prev_ret = entry.ret_rva;
        let ret_addr = serializers.wrapping_add(entry.ret_rva as usize);
        let call_addr = ret_addr.wrapping_sub(5);
        let je_addr = ret_addr.wrapping_add(entry.je_off as usize);
        // SAFETY: `call_addr` and `ret_addr + je_off` lie inside verified serializer functions in `.text`.
        let ok = unsafe {
            call_target(call_addr, patch::stock(call_addr)) == Some(resize_addr)
                && patch::stock(ret_addr) == [0x90]
                && je_target(je_addr, patch::stock(je_addr))
                    == Some(serializers.wrapping_add(entry.resume_rva as usize))
        };
        if !ok {
            return Err(patch::Error::UnexpectedCode(call_addr));
        }
    }

    let detour = BytePatch {
        at: resize_addr,
        expected: &BITSET_RESIZE_PROLOGUE,
        replacement: &detour_resize(resize_addr)?,
    };
    // SAFETY: the 14 prologue bytes are position-independent, and the plan checks them and the clone call.
    unsafe {
        plan.calls(
            base,
            &[(CLONE_CALL_SITE.get(), CLONE_FN.get(), clone_hook as *const ())],
            Some(detour),
        )
    }
}

/// Checks that every verified component serializer in `this` shares one non-null `world`.
unsafe fn common_serializer_world(base: usize, ecs_clone: *const u8) -> Option<*const u8> {
    if ecs_clone.is_null() {
        return None;
    }
    // SAFETY: `0x3f971be..0x3f971cf` reads serializer pointer array at `+0x28` and count at `+0x34`.
    let (list, count) = unsafe {
        (
            ecs_clone.add(0x28).cast::<*const *const u8>().read_unaligned(),
            ecs_clone.add(0x34).cast::<i32>().read_unaligned(),
        )
    };
    let count = usize::try_from(count).ok()?;
    if list.is_null() || count == 0 {
        return None;
    }
    let dtor_addr = base.wrapping_add(SERIALIZER_DTOR_RVA.get());
    let clean_addr = base.wrapping_add(SERIALIZER_CLEANUP_RVA.get());
    let mut world: *const u8 = ptr::null();
    for i in 0..count {
        // SAFETY: `i < count` within the serializer list owned by `ecs_clone`.
        let ser = unsafe { *list.add(i) };
        if ser.is_null() {
            continue;
        }
        // SAFETY: every serializer starts with its vtable pointer (`+0`) and `world*` (`+8`).
        let (vt, ser_world) = unsafe {
            (
                ser.cast::<*const usize>().read_unaligned(),
                ser.add(8).cast::<*const u8>().read_unaligned(),
            )
        };
        if vt.is_null() {
            continue;
        }
        // SAFETY: verified serializer vtables have dtor at slot 0 and cleanup at slot 3 (`+0x18`).
        let is_ours = unsafe { *vt == dtor_addr && *vt.add(3) == clean_addr };
        if !is_ours {
            continue;
        }
        if ser_world.is_null() {
            return None;
        }
        if world.is_null() {
            world = ser_world;
        } else if world != ser_world {
            return None;
        }
    }
    (!world.is_null()).then_some(world)
}

unsafe extern "system" fn clone_hook(
    ecs_clone: *mut u8,
    out: *mut u8,
    span: *const HandleSpan,
    excluded: *const u8,
) -> u8 {
    let base = GAME.load(Ordering::Acquire);
    let mut armed = false;
    if !span.is_null()
        // SAFETY: `ecs_clone` is the live ECS cloner passed to `0x3f96f80`.
        && let Some(world) = unsafe { common_serializer_world(base, ecs_clone) }
    {
        // SAFETY: `span` holds `[begin, end)` of `u64` handles.
        let (begin, end) = unsafe { ((*span).begin, (*span).end) };
        if !begin.is_null() && end > begin {
            let bytes = (end as usize).wrapping_sub(begin as usize);
            let len = bytes >> 3;
            // SAFETY: `[world + 0x210]` is `entity_mgr`, `[world + 0x340]` is `override_mgr`.
            let (entity_mgr, override_mgr) = unsafe {
                (
                    world.add(0x210).cast::<*const u8>().read_unaligned(),
                    world.add(0x340).cast::<*const u8>().read_unaligned(),
                )
            };
            if len > 0 && bytes.trailing_zeros() >= 3 && !entity_mgr.is_null() {
                // SAFETY: `entity_mgr` holds the archetype pointer table at `+0` and lookup table at `+0x50`.
                let arch_table = unsafe { entity_mgr.cast::<*const usize>().read_unaligned() };
                if !arch_table.is_null() {
                    // SAFETY: `[begin..begin+len]` is the caller's live handle span.
                    let handles = unsafe { core::slice::from_raw_parts(begin, len) };
                    // SAFETY: verified `0x4009d30` entity slot lookup.
                    let lookup = unsafe { function!(base.wrapping_add(ENTITY_LOOKUP_FN.get()) => EntityLookupFn) };
                    // SAFETY: `entity_mgr + 0x50` is the entity directory passed to `0x4009d30`.
                    let dir = unsafe { entity_mgr.add(0x50) };
                    TRANSPOSE.with(|cell| {
                        if let Ok(mut guard) = cell.try_borrow_mut() {
                            guard.build(handles, override_mgr as usize, |handle| {
                                if !is_valid_handle_format(handle) {
                                    return None;
                                }
                                // SAFETY: `dir` and `arch_table` live for the entire `0x3f96f80` call.
                                unsafe {
                                    let slot = lookup(dir, handle);
                                    if slot.is_null() {
                                        return None;
                                    }
                                    let arch_idx = usize::from(slot.read_unaligned());
                                    let arch = *arch_table.add(arch_idx);
                                    (arch != 0).then_some(arch)
                                }
                            });
                            armed = guard.active;
                        }
                    });
                }
            }
        }
    }

    // SAFETY: verified `0x3f96f80` preserves validation, exclusion, payload, pack, and cleanup.
    let result = unsafe {
        let orig = function!(base.wrapping_add(CLONE_FN.get()) => CloneFn);
        orig(ecs_clone, out, span, excluded)
    };

    if armed {
        TRANSPOSE.with(|cell| {
            if let Ok(mut guard) = cell.try_borrow_mut() {
                guard.clear();
            }
        });
    }
    result
}

/// Captures the caller's return address and stack return slot without disturbing `rsp` or ABI.
#[unsafe(naked)]
// untested: coverage cannot see a naked function. The test of `clone_hook` calls it.
unsafe extern "system" fn bitset_resize_entry() {
    core::arch::naked_asm!(
        "mov r8, [rsp]",
        "lea r9, [rsp]",
        "jmp {}",
        sym bitset_resize_hook,
    );
}

unsafe fn bitset_words_mut(bs: &mut NativeBitSet, expected_bits: usize) -> Option<&mut [u64]> {
    if usize::try_from(bs.count).ok() != Some(expected_bits) || bs.cap < bs.count || bs.cap <= 0 {
        return None;
    }
    if bs.cap <= 64 {
        // SAFETY: inline 64-bit bitset stores its single word directly at `bs.data`.
        return Some(unsafe { core::slice::from_raw_parts_mut((&raw mut bs.data).cast::<u64>(), 1) });
    }
    if bs.data == 0 || (bs.cap & 63) != 0 {
        return None;
    }
    let num_words = (bs.cap.cast_unsigned() as usize) >> 6;
    if num_words.checked_mul(64)? < expected_bits {
        return None;
    }
    // SAFETY: `0x411a3e0` just allocated `num_words` zeroed `u64` words at `bs.data`.
    Some(unsafe { core::slice::from_raw_parts_mut(bs.data as *mut u64, num_words) })
}

#[inline]
fn lookup_serializer(serializers: usize, ret_addr: usize) -> Option<SerializerEntry> {
    let ret_rva = u32::try_from(ret_addr.checked_sub(serializers)?).ok()?;
    let idx = SERIALIZERS.binary_search_by_key(&ret_rva, |e| e.ret_rva).ok()?;
    SERIALIZERS.get(idx).copied()
}

#[expect(
    clippy::too_many_lines,
    reason = "one arm per serializer family, with the layout each relies on"
)]
unsafe fn try_fill_transposed(base: usize, bitset: *mut NativeBitSet, count: i32, ret_addr: usize) -> Option<usize> {
    let serializers = base.wrapping_add_signed(SERIALIZER_SHIFT.get());
    let entry = lookup_serializer(serializers, ret_addr)?;
    let expected = usize::try_from(count).ok()?;
    if expected == 0 || bitset.is_null() {
        return None;
    }
    // SAFETY: `entry.comp_rva` is the pinned `u16` component-ID global inside the game image.
    let raw_comp_id = unsafe {
        let components = base.wrapping_add(COMPONENT_SHIFT.get());
        (components.wrapping_add(entry.comp_rva as usize) as *const u16).read_unaligned()
    };
    let comp_bit = usize::from(raw_comp_id & 0x7fff);
    if comp_bit >= MAX_COMPONENT_BIT {
        return None;
    }
    let comp_word = comp_bit >> 6;
    let comp_mask = 1_u64 << (comp_bit & 63);

    TRANSPOSE.with(|cell| {
        let mut guard = cell.try_borrow_mut().ok()?;
        if !guard.active || guard.handles.len() != expected {
            return None;
        }
        // SAFETY: `bitset` was just resized by stock `0x411a3e0` on the serializer's stack.
        let words = unsafe { bitset_words_mut(&mut *bitset, expected)? };

        match entry.kind {
            KIND_ORDINARY => {
                guard.fill_ordinary(words, |arch| {
                    // SAFETY: archetype bitmask lives at `[arch + 0..0x110]`, `comp_word < 34`.
                    unsafe { (*((arch as *const u64).add(comp_word)) & comp_mask) != 0 }
                });
            }
            KIND_OVERRIDE => {
                let ov_mgr = guard.override_mgr as *const u8;
                if ov_mgr.is_null() {
                    return None;
                }
                // SAFETY: both active layer maps and their counts come from the live override manager.
                let (layer0, layer1) = unsafe {
                    (
                        active_override_map(ov_mgr, OVERRIDE_LAYER0_TABLE_OFF, 0, comp_bit, comp_word, comp_mask),
                        active_override_map(
                            ov_mgr,
                            OVERRIDE_LAYER1_TABLE_OFF,
                            OVERRIDE_LAYER1_MASK_OFF,
                            comp_bit,
                            comp_word,
                            comp_mask,
                        ),
                    )
                };
                let has_bit = |arch: usize| {
                    // SAFETY: archetype bitmask lives at `[arch + 0..0x110]`, `comp_word < 34`.
                    unsafe { (*((arch as *const u64).add(comp_word)) & comp_mask) != 0 }
                };
                let entries = [layer0, layer1]
                    .into_iter()
                    .flatten()
                    .map(|(_, count)| count)
                    .sum::<usize>();
                // Layer 0 wins, so it comes last.
                let views: Option<Vec<_>> = [layer1, layer0]
                    .into_iter()
                    .flatten()
                    // SAFETY: both maps are initialized override maps inside `override_mgr`.
                    .map(|(map, _)| unsafe { OverrideMap::view(map) })
                    .collect();
                if let Some(views) = views.filter(|_| entries <= expected.saturating_mul(2)) {
                    guard.fill_ordinary(words, has_bit);
                    if !views.is_empty() {
                        guard.ensure_index();
                    }
                    for view in views {
                        // SAFETY: `view` validated every chunk of this live map.
                        unsafe { guard.apply_override_map(view, words) };
                    }
                } else {
                    // SAFETY: verified `0x400cc70` override entry lookup.
                    let ov_lookup =
                        unsafe { function!(base.wrapping_add(OVERRIDE_LOOKUP_FN.get()) => OverrideLookupFn) };
                    guard.fill_override(words, has_bit, |handle| {
                        // SAFETY: `ov_mgr` lives for the entire `0x3f96f80` call.
                        unsafe {
                            let ptr = ov_lookup(ov_mgr, handle, raw_comp_id & 0x7fff);
                            (!ptr.is_null()).then(|| ptr.read_unaligned() != 0)
                        }
                    });
                }
            }
            KIND_SPARSE => {
                let sparse_id = raw_comp_id | 0x8000;
                // SAFETY: verified `0x5e14f0` sparse map lookup helper.
                let map_lookup =
                    unsafe { function!(base.wrapping_add(SPARSE_MAP_LOOKUP_FN.get()) => SparseMapLookupFn) };
                // SAFETY: verified `0x783b30` sparse hash-set membership helper.
                let set_contains =
                    unsafe { function!(base.wrapping_add(SPARSE_SET_CONTAINS_FN.get()) => SparseSetContainsFn) };
                guard.fill_sparse(
                    words,
                    |arch| {
                        // SAFETY: archetype sparse map lives at `arch + 0x2a0`, values at `arch + 0x2d0`.
                        unsafe {
                            let map = (arch as *const u8).add(0x2a0);
                            let idx = map_lookup(map, &raw const sparse_id);
                            if idx < 0 {
                                return None;
                            }
                            let values = map.add(0x30).cast::<*const u8>().read_unaligned();
                            if values.is_null() {
                                return None;
                            }
                            let set = values.add((idx.cast_unsigned() as usize) << 6);
                            // Skip probing empty sparse hash sets (`bucket_count == 0`).
                            if set.add(8).cast::<i32>().read_unaligned() == 0 {
                                return None;
                            }
                            Some(set as usize)
                        }
                    },
                    |sparse_set, handle| {
                        // SAFETY: `sparse_set` is a non-null `GameHashSet64` inside `arch`'s sparse table.
                        unsafe { set_contains(sparse_set as *const u8, &raw const handle) != 0 }
                    },
                );
            }
            _ => return None,
        }
        Some(serializers.wrapping_add(entry.resume_rva as usize))
    })
}

unsafe extern "system" fn bitset_resize_hook(
    bitset: *mut NativeBitSet,
    count: i32,
    ret_addr: usize,
    ret_slot: *mut usize,
) {
    // SAFETY: trampoline runs the verified 14-byte prologue of `0x411a3e0` and resumes at `0x411a3ee`.
    unsafe {
        let orig = function!(RESIZE_TRAMPOLINE.load(Ordering::Acquire) => BitSetResizeFn);
        orig(bitset, count);
    }
    let base = GAME.load(Ordering::Acquire);
    // SAFETY: `bitset` was just resized by `orig`, and `ret_slot` points to our return address on stack.
    if let Some(resume_addr) = unsafe { try_fill_transposed(base, bitset, count, ret_addr) } {
        // SAFETY: `L_popcnt` is the serializer's own `je` target with zero live loop registers.
        unsafe { ret_slot.write(resume_addr) };
    }
}

#[cfg(test)]
#[allow(clippy::arithmetic_side_effects, reason = "an overflow should fail the test")]
mod tests {
    use super::*;

    fn naive_bitset(len: usize, pred: impl Fn(usize) -> bool) -> Vec<u64> {
        let mut words = vec![0_u64; len.div_ceil(64).max(1)];
        for i in 0..len {
            if pred(i) {
                words[i >> 6] |= 1_u64 << (i & 63);
            }
        }
        words
    }

    #[test]
    fn serializer_table_is_sorted_and_has_exact_family_counts() {
        assert_eq!(SERIALIZERS.len(), 513);
        let mut ord = 0_usize;
        let mut ov = 0_usize;
        let mut sp = 0_usize;
        for w in SERIALIZERS.windows(2) {
            assert!(w[0].ret_rva < w[1].ret_rva);
        }
        for e in &SERIALIZERS {
            match e.kind {
                KIND_ORDINARY => ord += 1,
                KIND_OVERRIDE => ov += 1,
                KIND_SPARSE => sp += 1,
                other => panic!("unexpected kind {other}"),
            }
        }
        assert_eq!((ord, ov, sp), (206, 252, 55));
    }

    #[test]
    fn transpose_handles_empty_span_invalid_handles_and_word_boundaries() {
        let mut idx = TransposeIndex::default();
        idx.build(&[], 0, |_| None);
        assert!(idx.active);
        assert!(idx.groups.is_empty());

        for len in [1_usize, 63, 64, 65, 128, 129, 257] {
            let mut handles = Vec::with_capacity(len);
            for i in 0..len {
                let h = match i % 7 {
                    0 => SENTINEL_HANDLE,
                    1 => (0x41_u64 << 54) | (i as u64),
                    _ => (1_u64 << 54) | (i as u64),
                };
                handles.push(h);
            }
            let resolve = |h: u64| -> Option<usize> {
                if !is_valid_handle_format(h) {
                    return None;
                }
                let i = (h & 0xffff) as usize;
                if i.is_multiple_of(5) {
                    return None;
                }
                Some(match i % 3 {
                    0 => 100,
                    1 => 200,
                    _ => 300,
                })
            };
            let has_bit = |arch: usize| arch == 100 || arch == 300;
            idx.build(&handles, 0, resolve);

            let mut actual = vec![0_u64; len.div_ceil(64).max(1)];
            idx.fill_ordinary(&mut actual, has_bit);
            let expected = naive_bitset(len, |i| resolve(handles[i]).is_some_and(has_bit));
            assert_eq!(actual, expected, "ordinary parity failed at len={len}");
        }
    }

    #[test]
    fn override_null_clears_and_nonnull_sets_matching_naive_scan() {
        let len = 135_usize;
        let handles: Vec<u64> = (0..len)
            .map(|i| {
                if i == 3 {
                    SENTINEL_HANDLE
                } else {
                    (2_u64 << 54) | (i as u64)
                }
            })
            .collect();
        let resolve = |h: u64| -> Option<usize> {
            if !is_valid_handle_format(h) {
                return None;
            }
            let i = (h & 0xffff) as usize;
            if i == 64 {
                return None;
            }
            Some(if i.is_multiple_of(2) { 10 } else { 20 })
        };
        let has_bit = |arch: usize| arch == 10;
        let lookup_override = |h: u64| -> Option<bool> {
            let i = (h & 0xffff) as usize;
            match i {
                0 | 62 | 66 | 128 => Some(false),
                1 | 63 | 64 | 65 | 129 => Some(true),
                _ => None,
            }
        };

        let mut idx = TransposeIndex::default();
        idx.build(&handles, 0x1000, resolve);

        let mut actual_active = vec![0_u64; len.div_ceil(64)];
        idx.fill_override(&mut actual_active, has_bit, lookup_override);
        let expected_active = naive_bitset(len, |i| {
            let h = handles[i];
            if !is_valid_handle_format(h) {
                return false;
            }
            if let Some(ov) = lookup_override(h) {
                ov
            } else {
                resolve(h).is_some_and(has_bit)
            }
        });
        assert_eq!(actual_active, expected_active);
    }

    /// A leaked map in the layout of the game, with one chunk of 32 entries.
    fn override_map(entries: &[(u64, bool)]) -> OverrideMap {
        let mut keys = vec![0_u64; 32];
        let mut values = vec![[0_u64; 2]; 32];
        for (index, &(handle, present)) in entries.iter().enumerate() {
            keys[index] = handle;
            values[index][0] = u64::from(present);
        }
        let key_chunks: &[*const u64] = vec![keys.leak().as_ptr()].leak();
        let value_chunks: &[*const [u64; 2]] = vec![values.leak().as_ptr()].leak();
        let map = vec![0_u64; 16].leak().as_mut_ptr().cast::<u8>();
        // SAFETY: `map` is a 0x80-byte backing store, and everything it points to is leaked.
        unsafe {
            map.add(MAP_COUNT_OFF)
                .cast::<i32>()
                .write_unaligned(i32::try_from(entries.len()).unwrap());
            map.add(MAP_KEY_SHIFT_OFF).cast::<u16>().write_unaligned(5);
            map.add(MAP_VALUE_SHIFT_OFF).cast::<u16>().write_unaligned(5);
            map.add(MAP_KEY_CHUNKS_OFF)
                .cast::<*const *const u64>()
                .write_unaligned(key_chunks.as_ptr());
            map.add(MAP_VALUE_CHUNKS_OFF)
                .cast::<*const *const [u64; 2]>()
                .write_unaligned(value_chunks.as_ptr());
            OverrideMap::view(map).expect("valid map")
        }
    }

    #[test]
    fn override_map_iteration_matches_native_layer_order_and_duplicates() {
        let layer1_entries = [
            (2_u64, true),
            (4, false),
            (6, true),
            (SENTINEL_HANDLE, true),
            (999, true),
        ];
        let layer0_entries = [(2_u64, false), (4, true), (6, false), (8, true)];
        let view1 = override_map(&layer1_entries);
        let view0 = override_map(&layer0_entries);

        let len = 140_usize;
        let mut handles = Vec::with_capacity(len);
        for i in 0..len {
            let h = match i % 11 {
                0 => SENTINEL_HANDLE,
                3 => (2_u64 << 54) | 2, // duplicate handle
                5 => (2_u64 << 54) | 4,
                7 => (2_u64 << 54) | 6,
                9 => (2_u64 << 54) | 8,
                _ => (2_u64 << 54) | (i as u64),
            };
            handles.push(h);
        }
        let resolve = |h: u64| -> Option<usize> {
            if !is_valid_handle_format(h) {
                return None;
            }
            let i = (h & 0xffff) as usize;
            if i == 64 {
                return None;
            }
            Some(if i.is_multiple_of(2) { 10 } else { 20 })
        };
        let has_bit = |arch: usize| arch == 10;
        let lookup = |entries: &[(u64, bool)], handle: u64| -> Option<bool> {
            entries.iter().find(|&&(h, _)| h == handle).map(|&(_, present)| present)
        };

        let mut idx = TransposeIndex::default();
        idx.build(&handles, 0x1000, resolve);
        let mut actual = vec![0_u64; len.div_ceil(64)];
        idx.ensure_index();
        idx.fill_ordinary(&mut actual, has_bit);
        // SAFETY: the synthetic maps are initialized and live for this call.
        unsafe {
            idx.apply_override_map(view1, &mut actual);
            idx.apply_override_map(view0, &mut actual);
        }
        let expected = naive_bitset(len, |i| {
            let h = handles[i];
            if !is_valid_handle_format(h) {
                return false;
            }
            if let Some(value) = lookup(&layer0_entries, h) {
                value
            } else if let Some(value) = lookup(&layer1_entries, h) {
                value
            } else {
                resolve(h).is_some_and(has_bit)
            }
        });
        assert_eq!(actual, expected);
    }

    #[test]
    fn sparse_set_iteration_matches_native_membership_and_group_filter() {
        const ARCH_A: usize = 0x1000;
        const ARCH_B: usize = 0x2000;
        let h1 = (1_u64 << 54) | 1;
        let h2 = (1_u64 << 54) | 2;
        let h3 = (1_u64 << 54) | 3;
        let handles = vec![h1, h1, h2, h3, SENTINEL_HANDLE];
        let resolve = |h: u64| -> Option<usize> {
            if !is_valid_handle_format(h) {
                return None;
            }
            match h & 0xffff {
                1 | 2 => Some(ARCH_A),
                3 => Some(ARCH_B),
                _ => None,
            }
        };
        let mut idx = TransposeIndex::default();
        idx.build(&handles, 0, resolve);

        let buckets = vec![0_i32].into_boxed_slice();
        let next = vec![1_i32, -1].into_boxed_slice();
        let keys = vec![h1, h3].into_boxed_slice();
        let mut set = Box::new([0_u64; 8]);
        let base = set.as_mut_ptr().cast::<u8>();
        // SAFETY: synthetic `GameHashSet64` layout with arrays kept alive for the call.
        unsafe {
            base.add(SPARSE_SET_BUCKETS_OFF)
                .cast::<*const i32>()
                .write_unaligned(buckets.as_ptr());
            base.add(SPARSE_SET_BUCKET_COUNT_OFF).cast::<i32>().write_unaligned(1);
            base.add(SPARSE_SET_NEXT_OFF)
                .cast::<*const i32>()
                .write_unaligned(next.as_ptr());
            base.add(SPARSE_SET_KEYS_OFF)
                .cast::<*const u64>()
                .write_unaligned(keys.as_ptr());
        }
        let set_ptr = set.as_ptr() as usize;
        let mut actual = vec![0_u64; 1];
        idx.fill_sparse(
            &mut actual,
            |arch| (arch == ARCH_A).then_some(set_ptr),
            |_, _| panic!("small sparse set must use transposed iteration"),
        );
        let expected = naive_bitset(handles.len(), |i| {
            let h = handles[i];
            resolve(h) == Some(ARCH_A) && (h == h1 || h == h3)
        });
        assert_eq!(actual, expected);

        // Large bucket count keeps the native membership fallback.
        // SAFETY: update the synthetic bucket count field for the fallback threshold.
        unsafe {
            base.add(SPARSE_SET_BUCKET_COUNT_OFF).cast::<i32>().write_unaligned(9);
        }
        let mut fallback = vec![0_u64; 1];
        idx.fill_sparse(
            &mut fallback,
            |arch| (arch == ARCH_A).then_some(set_ptr),
            |_, handle| {
                // Direct membership check over the synthetic chain, independent of bucket count.
                handle == h1 || handle == h3
            },
        );
        assert_eq!(fallback, expected);
    }

    const BIT: usize = 70;
    const COUNT: i32 = 130;

    thread_local! {
        /// The address that a serializer returns to, and how many bits it asks for.
        static CALLER: core::cell::Cell<(usize, i32)> = const { core::cell::Cell::new((0, 0)) };
        /// The bits of the last serializer, and where it went on.
        static SEEN: core::cell::RefCell<(Vec<u64>, usize)> = const { core::cell::RefCell::new((Vec::new(), 0)) };
    }

    unsafe extern "system" fn game_resize(bitset: *mut NativeBitSet, count: i32) {
        let words = usize::try_from(count).unwrap().div_ceil(64);
        let cap = i32::try_from(words * 64).unwrap();
        let data = if words > 1 {
            vec![0_u64; words].leak().as_ptr() as usize
        } else {
            0
        };
        // SAFETY: the bitset of `game_clone`.
        unsafe { bitset.write(NativeBitSet { data, count, cap }) };
    }

    /// Kind of the entity: 0 has the component, 1 does not. Every fifth one is gone.
    unsafe extern "system" fn game_lookup(_: *const u8, handle: u64) -> *const u16 {
        static KINDS: [u16; 2] = [0, 1];
        if handle.is_multiple_of(5) {
            ptr::null()
        } else {
            &raw const KINDS[usize::from(!handle.is_multiple_of(3))]
        }
    }

    /// One serializer: makes room for its bits and then goes on where the hook says.
    unsafe extern "system" fn game_clone(_: *mut u8, _: *mut u8, _: *const HandleSpan, _: *const u8) -> u8 {
        type Resize = unsafe extern "system" fn(*mut NativeBitSet, i32);
        let (caller, count) = CALLER.get();
        let empty = || NativeBitSet {
            data: 0,
            count: 0,
            cap: 0,
        };
        let (mut bits, mut other, mut next) = (empty(), empty(), caller);
        // SAFETY: as in a serializer. The entry finds this function as its caller, which is no serializer.
        unsafe {
            bitset_resize_hook(&raw mut bits, count, caller, &raw mut next);
            function!(bitset_resize_entry as *const () as usize => Resize)(&raw mut other, COUNT);
            let words = |bits: &mut NativeBitSet| {
                bitset_words_mut(bits, usize::try_from(bits.count).unwrap())
                    .unwrap()
                    .to_vec()
            };
            assert_eq!(words(&mut other), [0; 3]);
            SEEN.set((words(&mut bits), next));
        }
        3
    }

    #[test]
    #[cfg_attr(miri, ignore = "runs machine code")]
    fn known_serializers_get_their_bits_and_others_find_them_alone() {
        let base = crate::fake_game::map(
            0x0684_0000,
            &[
                (CLONE_FN.get(), game_clone as *const () as usize),
                (ENTITY_LOOKUP_FN.get(), game_lookup as *const () as usize),
            ],
        );
        GAME.store(base, Ordering::Release);
        RESIZE_TRAMPOLINE.store(game_resize as *const () as usize, Ordering::Release);
        let entry = SERIALIZERS.iter().find(|entry| entry.kind == KIND_ORDINARY).unwrap();
        // SAFETY: the number of the component, in the stand-in image.
        unsafe { ((base + entry.comp_rva as usize) as *mut u16).write_unaligned(u16::try_from(BIT).unwrap()) };

        let mut kinds = [[0_u64; 36]; 2];
        kinds[0][BIT / 64] = 1 << (BIT % 64);
        let table = kinds.each_ref().map(|kind| kind.as_ptr() as usize);
        let entities = [table.as_ptr() as usize; 12];
        let mut worlds = [[0_usize; 0x348 / 8]; 2];
        for world in &mut worlds {
            world[0x210 / 8] = entities.as_ptr() as usize;
        }
        let ours = [
            base + SERIALIZER_DTOR_RVA.get(),
            0,
            0,
            base + SERIALIZER_CLEANUP_RVA.get(),
        ];
        let foreign = [1_usize; 4];
        let serializer =
            |functions: &[usize; 4], world: usize| [functions.as_ptr() as usize, worlds[world].as_ptr() as usize];
        let (first, second, elsewhere, unknown) = (
            serializer(&ours, 0),
            serializer(&ours, 0),
            serializer(&ours, 1),
            serializer(&foreign, 1),
        );
        let handles: Vec<u64> = (0..u64::try_from(COUNT).unwrap()).map(|id| 1 << 54 | id).collect();
        let returns = base + entry.ret_rva as usize;

        // Returns the bits, and whether the serializer could skip its own search.
        let clone = |serializers: &[&[usize; 2]], handles: &[u64], returns: usize, count: i32| {
            CALLER.set((returns, count));
            let list: Vec<usize> = serializers.iter().map(|one| one.as_ptr() as usize).collect();
            let mut cloner = [0_usize; 7];
            cloner[5] = list.as_ptr() as usize;
            cloner[6] = list.len() << 32;
            let range = handles.as_ptr_range();
            let span = HandleSpan {
                begin: range.start,
                end: range.end,
            };
            // SAFETY: laid out like the game's objects.
            let done = unsafe {
                clone_hook(
                    cloner.as_mut_ptr().cast(),
                    ptr::null_mut(),
                    &raw const span,
                    ptr::null(),
                )
            };
            assert_eq!(done, 3);
            let (bits, next) = SEEN.take();
            assert!(next == returns || next == base + entry.resume_rva as usize);
            (bits, next != returns)
        };
        let expected = naive_bitset(handles.len(), |at| {
            !handles[at].is_multiple_of(5) && handles[at].is_multiple_of(3)
        });
        assert_ne!(expected, [0; 3]);
        let alone = (vec![0; 3], false);
        assert_eq!(
            clone(&[&first, &unknown, &second], &handles, returns, COUNT),
            (expected, true)
        );
        assert_eq!(
            clone(&[&first], &handles, returns + 1, COUNT),
            alone,
            "an unknown caller"
        );
        assert_eq!(
            clone(&[&first], &handles[1..], returns, COUNT),
            alone,
            "bits for something else"
        );
        assert_eq!(
            clone(&[&first, &elsewhere], &handles, returns, COUNT),
            alone,
            "two worlds"
        );
        assert_eq!(clone(&[&unknown], &handles, returns, COUNT), alone);
        assert_eq!(clone(&[], &handles, returns, COUNT), alone);
        assert_eq!(clone(&[&first], &[], returns, COUNT), alone);
        // Nothing is left for a serializer that runs later without the hook.
        CALLER.set((returns, COUNT));
        // SAFETY: the stand-in uses no pointer.
        unsafe { game_clone(ptr::null_mut(), ptr::null_mut(), ptr::null(), ptr::null()) };
        assert_eq!(SEEN.take(), (vec![0; 3], returns));
    }
}
