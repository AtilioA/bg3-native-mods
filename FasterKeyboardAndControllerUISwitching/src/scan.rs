//! Records and replays XAML dependency scans so restored pages are not parsed twice.

use core::{
    ffi::{CStr, c_char, c_void},
    ptr,
};
use std::collections::BTreeMap;

use crate::game::uri;

/// Inline copy of a Noesis `Uri` (`0x210` bytes).
///
/// Only valid for URIs whose inline flag (byte `+7`) is non-zero, so the buffer holds no external pointers.
#[repr(C, align(8))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct InlineUri([u8; uri::SIZE]);

impl InlineUri {
    /// Copies `raw` if it is a non-null, NUL-terminated inline Noesis `Uri`.
    ///
    /// # Safety
    /// `raw` must be null or point to a valid Noesis `Uri` (`0x210` bytes).
    #[must_use]
    pub unsafe fn copy_from(raw: *const c_void) -> Option<Self> {
        if raw.is_null() {
            return None;
        }
        // SAFETY: caller guarantees `raw` is a readable `Uri`.
        let bytes = unsafe { ptr::read_unaligned(raw.cast::<[u8; uri::SIZE]>()) };
        if *bytes.get(uri::INLINE_FLAG)? == 0 {
            return None;
        }
        let text = bytes.get(uri::TEXT..uri::TEXT.checked_add(uri::MAX_INLINE_TEXT)?)?;
        text.contains(&0).then_some(Self(bytes))
    }

    /// Raw pointer suitable for passing to a Noesis dependency callback.
    #[must_use]
    pub const fn as_ptr(&self) -> *const c_void {
        self.0.as_ptr().cast()
    }
}

/// Reads the string key of a Noesis `Uri` (inline or heap-backed).
///
/// # Safety
/// `raw` must be null or point to a valid Noesis `Uri`.
#[must_use]
pub unsafe fn uri_key(raw: *const c_void) -> Option<Box<[u8]>> {
    if raw.is_null() {
        return None;
    }
    // SAFETY: caller guarantees `raw` is a valid Noesis `Uri` with inline flag at +7 and text/ptr at +8.
    let text_ptr = unsafe {
        let inline = ptr::read(raw.byte_add(uri::INLINE_FLAG).cast::<u8>()) != 0;
        if inline {
            raw.byte_add(uri::TEXT).cast::<c_char>()
        } else {
            ptr::read_unaligned(raw.byte_add(uri::TEXT).cast::<*const c_char>())
        }
    };
    if text_ptr.is_null() {
        return None;
    }
    // SAFETY: Noesis `Uri` stores a NUL-terminated C string.
    let bytes = unsafe { CStr::from_ptr(text_ptr) }.to_bytes();
    (!bytes.is_empty()).then(|| bytes.into())
}

/// One recorded `(uri, dependency_type)` emission from `GetXamlDependencies`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RecordedDependency {
    /// Inline copy of the dependency URI.
    pub uri: InlineUri,
    /// Noesis `XamlDependencyType` enum value.
    pub kind: i32,
}

/// Recorded dependency lists keyed by source XAML URI.
#[derive(Debug)]
pub struct ScanCache {
    entries: BTreeMap<Box<[u8]>, Vec<RecordedDependency>>,
}

impl ScanCache {
    /// An empty cache.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            entries: BTreeMap::new(),
        }
    }

    /// Clones the recorded dependencies for `key` so the caller can release any lock before replaying.
    #[must_use]
    pub fn get(&self, key: &[u8]) -> Option<Vec<RecordedDependency>> {
        self.entries.get(key).cloned()
    }

    /// Stores the recorded dependencies for `key`.
    pub fn insert(&mut self, key: Box<[u8]>, deps: Vec<RecordedDependency>) {
        self.entries.insert(key, deps);
    }

    /// Drops all recorded entries.
    pub fn clear(&mut self) {
        self.entries.clear();
    }
}

impl Default for ScanCache {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
#[allow(
    clippy::arithmetic_side_effects,
    clippy::indexing_slicing,
    clippy::unwrap_used,
    reason = "test fixtures use fixed buffers"
)]
mod tests {
    use super::*;

    fn make_inline_uri(text: &[u8]) -> [u8; uri::SIZE] {
        let mut buf = [0_u8; uri::SIZE];
        let len = u32::try_from(text.len()).unwrap();
        buf[0..4].copy_from_slice(&len.to_le_bytes());
        buf[4..8].copy_from_slice(&0x0100_01ff_u32.to_le_bytes());
        buf[uri::TEXT..uri::TEXT + text.len()].copy_from_slice(text);
        buf[uri::TEXT + text.len()] = 0;
        buf
    }

    #[test]
    fn copies_inline_uri_and_rejects_heap_backed() {
        let inline = make_inline_uri(b"/MainUI;component/Icons/foo.png");
        // SAFETY: valid inline Uri buffer.
        let copied = unsafe { InlineUri::copy_from(inline.as_ptr().cast()) };
        assert!(copied.is_some());
        // SAFETY: copied inline Uri is valid.
        let key = unsafe { uri_key(copied.unwrap().as_ptr()) };
        assert_eq!(key.as_deref(), Some(b"/MainUI;component/Icons/foo.png".as_slice()));

        // Heap-backed Uri (flag == 0): copy_from refuses it, uri_key still reads the pointer.
        let heap_str = b"/MainUI;component/Pages/HotBar.xaml\0";
        let mut heap_uri = [0_u8; uri::SIZE];
        heap_uri[uri::INLINE_FLAG] = 0;
        // SAFETY: the pointer fits in the buffer.
        unsafe { ptr::write_unaligned(heap_uri.as_mut_ptr().add(uri::TEXT).cast(), heap_str.as_ptr()) };
        // SAFETY: valid heap-backed Uri buffer.
        assert!(unsafe { InlineUri::copy_from(heap_uri.as_ptr().cast()) }.is_none());
        // SAFETY: valid heap-backed Uri buffer pointing to NUL-terminated bytes.
        let heap_key = unsafe { uri_key(heap_uri.as_ptr().cast()) };
        assert_eq!(
            heap_key.as_deref(),
            Some(b"/MainUI;component/Pages/HotBar.xaml".as_slice())
        );
    }

    #[test]
    fn rejects_unterminated_inline_uri() {
        let mut bad = [b'a'; uri::SIZE];
        bad[uri::INLINE_FLAG] = 1;
        // SAFETY: readable 0x210-byte buffer.
        assert!(unsafe { InlineUri::copy_from(bad.as_ptr().cast()) }.is_none());
    }

    #[test]
    fn caches_and_clears_recorded_dependencies() {
        let mut cache = ScanCache::new();
        let dep_buf = make_inline_uri(b"/MainUI;component/Icons/bar.png");
        // SAFETY: valid inline Uri buffer.
        let uri = unsafe { InlineUri::copy_from(dep_buf.as_ptr().cast()) }.unwrap();
        let dep = RecordedDependency { uri, kind: 0 };
        let key: Box<[u8]> = b"/MainUI;component/Pages/HotBar.xaml".as_slice().into();
        assert_eq!(cache.get(&key), None);
        cache.insert(key.clone(), vec![dep]);
        assert_eq!(cache.get(&key), Some(vec![dep]));
        cache.clear();
        assert_eq!(cache.get(&key), None);
    }
}
