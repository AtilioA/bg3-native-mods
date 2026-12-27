//! The game keeps every name once, in a table of 65535 chains sorted by hash. Finding one means walking its chain from
//! the start, and every step waits for memory. This remembers up to 16 entries of every chain and starts at the nearest
//! one before the target. The game's own code does the rest, so the table is the same as without this.
//!
//! When nobody uses a name anymore, the game walks the chain in the same way to take it out.

use core::sync::atomic::{AtomicI32, AtomicU32, AtomicU64, Ordering};
use std::sync::LazyLock;

use crate::{
    game::Build,
    patch::{self, Splice},
};

/// In the game's "find or add": `rdi` = the first link of the chain, from `r15` = table, `rax` = chain, `r12d` = hash.
const START_CODE: [u8; 9] = [0x49, 0x8d, 0x3c, 0xc7, 0x48, 0x89, 0x7c, 0x24, 0x20];
/// There, after it found the name and counted the new user: `rsi` = entry.
const FOUND_CODE: [u8; 6] = [0x48, 0x8b, 0x7d, 0x87, 0x89, 0x1f];
/// There, after it added the name: `[rbp+7]` = entry, `eax` = result, which the replaced code stores.
const ADDED_CODE: [u8; 6] = [0x48, 0x8b, 0x5d, 0x87, 0x89, 0x03];

/// In the game's "release": `rsi` = the first link of the chain, from `r15` = table, `rsi` = chain. The entry is in `r12`.
const RELEASE_CODE: [u8; 9] = [0x49, 0x8d, 0x34, 0xf7, 0x48, 0x89, 0x74, 0x24, 0x20];

const CHAINS: usize = 65535;
/// Per chain, by the highest bits of the hash.
const PARTS: usize = 16;
const ADDRESS_BITS: u32 = 48;

/// Start of a table entry.
#[repr(C)]
struct Entry {
    hash: u32,
    users: AtomicI32,
    length: u32,
    id: u32,
    next: AtomicU64,
}

/// An entry's address, and above it the 16 hash bits that follow those that select the part. 0 if there is none.
/// The entry counts us as a user, so the game never removes it.
static KEPT: LazyLock<Box<[AtomicU64]>> =
    LazyLock::new(|| (0..CHAINS.saturating_mul(PARTS)).map(|_| AtomicU64::new(0)).collect());
static COUNT: AtomicU32 = AtomicU32::new(0);

/// # Safety
/// `base` must be the executable matching `build`, and its code must not have started.
pub(crate) unsafe fn install(base: usize, build: &Build) -> Result<(), patch::Error> {
    let (start_rva, found_rva, added_rva) = build.strings;
    LazyLock::force(&KEPT);
    let mut start = vec![
        0x49, 0x8d, 0x0c, 0xc7, // lea rcx, [r15+rax*8]
        0x44, 0x89, 0xe2, // mov edx, r12d
    ];
    patch::call(&mut start, start_of as *const () as usize);
    start.extend([
        0x48, 0x89, 0xc7, // mov rdi, rax
        0x48, 0x89, 0x7c, 0x24, 0x20, // mov [rsp+20h], rdi
    ]);
    let mut found = vec![0x48, 0x89, 0xf1]; // mov rcx, rsi
    patch::call(&mut found, keep as *const () as usize);
    found.extend(FOUND_CODE);
    let mut added = ADDED_CODE.to_vec();
    added.extend([0x48, 0x8b, 0x4d, 0x07]); // mov rcx, [rbp+7]
    patch::call(&mut added, keep as *const () as usize);
    // SAFETY: the replaced code is repeated or done by ours. All three places are followed by a call or by writes to
    // the registers a call may change, and the function keeps the stack ready for calls.
    unsafe {
        patch::splice(&[
            Splice {
                at: base.wrapping_add(start_rva),
                expected: &START_CODE,
                code: start,
            },
            Splice {
                at: base.wrapping_add(found_rva),
                expected: &FOUND_CODE,
                code: found,
            },
            Splice {
                at: base.wrapping_add(added_rva),
                expected: &ADDED_CODE,
                code: added,
            },
        ])
    }
}

/// Also starts there when the game takes out a name. A kept entry is never that name, because it is still used, and
/// never goes away. The game counts itself as a user of the entry before the name, so that it stays: not needed for the
/// one this starts at, as for the start of the chain.
///
/// # Safety
/// As [`install`].
pub(crate) unsafe fn install_release(base: usize, build: &Build) -> Result<(), patch::Error> {
    LazyLock::force(&KEPT);
    let mut code = vec![
        0x49, 0x8d, 0x0c, 0xf7, // lea rcx, [r15+rsi*8]
        0x41, 0x8b, 0x14, 0x24, // mov edx, [r12]
    ];
    patch::call(&mut code, start_of as *const () as usize);
    code.extend([
        0x48, 0x89, 0xc6, // mov rsi, rax
        0x48, 0x89, 0x74, 0x24, 0x20, // mov [rsp+20h], rsi
    ]);
    // SAFETY: as in `install`. The replaced code is followed by a call.
    unsafe {
        patch::splice(&[Splice {
            at: base.wrapping_add(build.name_release),
            expected: &RELEASE_CODE,
            code,
        }])
    }
}

/// The kept entries of the chain of `hash`, the part `hash` is in, and the bits after those.
fn place(hash: u32) -> (&'static [AtomicU64], usize, u64) {
    let chain = (hash as usize).checked_rem(CHAINS).unwrap_or_default();
    let first = chain.saturating_mul(PARTS);
    let kept = KEPT.get(first..first.saturating_add(PARTS)).unwrap_or_default();
    (kept, (hash >> 28) as usize, u64::from(hash >> 12 & 0xffff))
}

/// The link to start at: that of the last kept entry with a lower hash, or the first of the chain.
unsafe extern "system" fn start_of(chain: *const AtomicU64, hash: u32) -> *const AtomicU64 {
    let (kept, part, bits) = place(hash);
    let mut before = kept.iter().take(part.saturating_add(1)).rev();
    let same = before
        .next()
        .map(|entry| entry.load(Ordering::Acquire))
        .filter(|&entry| entry != 0 && entry >> ADDRESS_BITS < bits);
    let entry = same.or_else(|| {
        before
            .map(|entry| entry.load(Ordering::Acquire))
            .find(|&entry| entry != 0)
    });
    entry.map_or(chain, |entry| {
        let address = entry & ((1 << ADDRESS_BITS) - 1);
        // SAFETY: we are a user of this entry, so it stays.
        unsafe { &raw const (*(address as *const Entry)).next }
    })
}

/// Keeps an entry the caller is a user of, if there is none yet for its part of the chain.
unsafe extern "system" fn keep(entry: *const Entry) {
    // SAFETY: a table entry in use (caller).
    let (hash, users) = unsafe { ((*entry).hash, &(*entry).users) };
    let (kept, part, bits) = place(hash);
    let Some(kept) = kept.get(part) else { return };
    if kept.load(Ordering::Relaxed) != 0 {
        return;
    }
    users.fetch_add(1, Ordering::Relaxed);
    let value = entry as u64 | bits << ADDRESS_BITS;
    if kept
        .compare_exchange(0, value, Ordering::Release, Ordering::Relaxed)
        .is_err()
    {
        // Another thread was faster. The caller still is a user, so this is never the last one.
        users.fetch_sub(1, Ordering::Relaxed);
        return;
    }
    let count = COUNT.fetch_add(1, Ordering::Relaxed).wrapping_add(1);
    if count.is_power_of_two() && count >= 1 << 16 {
        crate::log(format_args!("strings: {count} entries kept"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn starts_before_the_target() {
        let entry = |hash| {
            Box::leak(Box::new(Entry {
                hash,
                users: AtomicI32::new(1),
                length: 0,
                id: 0,
                next: AtomicU64::new(0),
            }))
        };
        // All in chain 7.
        let hash = |step: u32| 7 + step * 65535;
        let (low, high) = (entry(hash(10)), entry(hash(60000)));
        let chain = AtomicU64::new(0);
        // SAFETY: our own entries.
        let start = |hash| unsafe { start_of(&raw const chain, hash) };
        assert_eq!(start(high.hash), &raw const chain);
        // SAFETY: as above.
        unsafe {
            keep(low);
            keep(high);
            keep(high);
        }
        assert_eq!(high.users.load(Ordering::Relaxed), 2);
        assert_eq!(start(hash(9)), &raw const chain);
        assert_eq!(start(low.hash), &raw const chain, "an entry must be findable itself");
        assert_eq!(start(hash(11)), &raw const low.next);
        assert_eq!(start(high.hash), &raw const low.next);
        assert_eq!(start(hash(60001)), &raw const high.next);
        assert_eq!(start(hash(65000)), &raw const high.next);
    }
}
