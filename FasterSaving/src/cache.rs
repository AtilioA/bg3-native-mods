//! Reuse complete Zstd frames for unchanged files between saves.
use std::{
    collections::HashMap,
    sync::{Arc, LazyLock, Mutex, PoisonError},
};

/// Maximum total compressed bytes retained in memory.
const MAX_CACHE_BYTES: usize = 64 * 1024 * 1024;
/// Only cache entries large enough to save noticeable compression time.
pub(crate) const MIN_CACHE_SRC_BYTES: usize = 128 * 1024;
/// Skip whole-file caching for huge mutable entries (`StorySave.bin`, `CTY_Main_A.lsf`) to avoid wasted BLAKE3 hashing.
pub(crate) const MAX_CACHE_SRC_BYTES: usize = 16 * 1024 * 1024;

#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq)]
pub(crate) struct CacheKey {
    pub(crate) src_len: usize,
    pub(crate) hash: [u8; 32],
}

impl CacheKey {
    #[must_use]
    pub(crate) fn compute(src: &[u8]) -> Option<Self> {
        if !(MIN_CACHE_SRC_BYTES..=MAX_CACHE_SRC_BYTES).contains(&src.len()) {
            return None;
        }
        let hash = *blake3::hash(src).as_bytes();
        Some(Self {
            src_len: src.len(),
            hash,
        })
    }
}

struct Entry {
    data: Arc<[u8]>,
    upgraded: bool,
    used: u64,
}

#[derive(Default)]
struct Cache {
    entries: HashMap<CacheKey, Entry>,
    bytes: usize,
    clock: u64,
}

static CACHE: LazyLock<Mutex<Cache>> = LazyLock::new(Mutex::default);

/// Keep the lock only for the lookup. Copy into game-owned buffers after releasing it.
pub(crate) fn lookup(key: CacheKey, upgraded_only: bool) -> Option<Arc<[u8]>> {
    let mut cache = CACHE.lock().unwrap_or_else(PoisonError::into_inner);
    cache.clock = cache.clock.wrapping_add(1);
    let now = cache.clock;
    let entry = cache.entries.get_mut(&key)?;
    if upgraded_only && !entry.upgraded {
        return None;
    }
    entry.used = now;
    Some(entry.data.clone())
}

/// Foreground compression and optional background repacks share the smallest valid frame.
pub(crate) fn insert(key: CacheKey, bytes: &[u8], upgraded: bool) {
    if bytes.len() > MAX_CACHE_BYTES {
        return;
    }
    let data: Arc<[u8]> = bytes.into();
    let mut cache = CACHE.lock().unwrap_or_else(PoisonError::into_inner);
    let mut upgraded = upgraded;
    if let Some(existing) = cache.entries.get_mut(&key) {
        if existing.data.len() <= data.len() {
            existing.upgraded |= upgraded;
            return;
        }
        upgraded |= existing.upgraded;
        let old_size = existing.data.len();
        cache.bytes = cache.bytes.saturating_sub(old_size);
    }
    cache.clock = cache.clock.wrapping_add(1);
    let used = cache.clock;
    cache.bytes = cache.bytes.saturating_add(data.len());
    cache.entries.insert(key, Entry { data, upgraded, used });
    // Bound metadata too, even when many distinct files compress to a few bytes.
    while cache.bytes > MAX_CACHE_BYTES || cache.entries.len() > 256 {
        let Some((&oldest, _)) = cache.entries.iter().min_by_key(|(_, entry)| entry.used) else {
            break;
        };
        if let Some(old) = cache.entries.remove(&oldest) {
            cache.bytes = cache.bytes.saturating_sub(old.data.len());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn outstanding_frames_survive_replacement_and_the_cache_stays_bounded() {
        let key = CacheKey::compute(&vec![42; MIN_CACHE_SRC_BYTES]).expect("eligible");
        insert(key, &[1; 1024], false);
        let first = lookup(key, false).expect("hit");
        assert!(lookup(key, true).is_none());
        insert(key, &[2; 512], true);
        insert(key, &[3; 1024], false);
        assert_eq!(&*first, &[1; 1024]);
        assert_eq!(&*lookup(key, true).expect("repacked"), &[2; 512]);

        let frame = vec![0; 300 * 1024];
        for n in 0_usize..600 {
            let key = CacheKey {
                src_len: n,
                hash: [0; 32],
            };
            insert(key, &frame[..1024 * (1 + n % 300)], false);
        }
        let cache = CACHE.lock().unwrap();
        assert_eq!(cache.bytes, cache.entries.values().map(|entry| entry.data.len()).sum());
        assert!(cache.bytes <= MAX_CACHE_BYTES && cache.entries.len() <= 256);
        assert!(cache.entries.keys().any(|key| key.src_len == 599));
    }
}
