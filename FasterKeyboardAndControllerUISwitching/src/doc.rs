//! Caches parsed Noesis XAML documents (`0x476bd80` output) so restored pages skip re-parsing XML.

use core::{ffi::c_void, ptr};
use std::collections::BTreeMap;

use crate::game::xaml_doc;

/// Heap storage for one Noesis `XamlParser` / document (`0x130` bytes, rounded to `0x140` at 16-byte alignment).
#[repr(C, align(16))]
pub struct DocStorage([u8; xaml_doc::STORAGE_SIZE]);

impl DocStorage {
    /// Zero-initialized heap storage ready for `parser_ctor`.
    #[must_use]
    pub fn allocate() -> ptr::NonNull<Self> {
        let boxed = Box::new(Self([0_u8; xaml_doc::STORAGE_SIZE]));
        // SAFETY: `Box::into_raw` is always non-null.
        unsafe { ptr::NonNull::new_unchecked(Box::into_raw(boxed)) }
    }

    /// Frees storage previously created by [`Self::allocate`] after its Noesis destructor has run.
    ///
    /// # Safety
    /// `ptr` must come from [`Self::allocate`], have no other owners, and have already been destructed.
    pub unsafe fn deallocate(ptr: ptr::NonNull<Self>) {
        // SAFETY: caller guarantees unique ownership from `allocate`.
        drop(unsafe { Box::from_raw(ptr.as_ptr()) });
    }
}

/// An owned parsed Noesis XAML document.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CachedDoc(ptr::NonNull<DocStorage>);

// SAFETY: one owner at a time; the game's allocator lets another thread free what a worker allocated.
unsafe impl Send for CachedDoc {}

impl CachedDoc {
    /// Wraps a constructed, parsed document storage pointer.
    #[must_use]
    pub const fn new(ptr: ptr::NonNull<DocStorage>) -> Self {
        Self(ptr)
    }

    /// Raw pointer to the Noesis `XamlParser` object.
    #[must_use]
    pub const fn as_ptr(self) -> *mut c_void {
        self.0.as_ptr().cast()
    }

    /// Underlying storage pointer for deallocation after `parser_dtor`.
    #[must_use]
    pub const fn storage(self) -> ptr::NonNull<DocStorage> {
        self.0
    }
}

/// Whether a cached document belongs to a style rebuild (freed once both modes are cached) or a restored page.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DocKind {
    /// Loaded during a style dictionary rebuild.
    Style,
    /// Loaded during `restoreState` (HUD pages and their nested dictionaries).
    Page,
}

#[derive(Debug)]
struct Entry<T> {
    doc: T,
    kind: DocKind,
    in_use: bool,
}

/// Result of attempting to check out a cached document.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Checkout<T> {
    /// Document was idle and is now checked out.
    Hit(T),
    /// Document is already checked out by an outer frame; caller should parse normally.
    Busy,
    /// Document is not cached yet.
    Miss,
}

/// Cache of parsed XAML documents with re-entrancy (`in_use`) tracking and deferred eviction.
#[derive(Debug)]
pub struct DocCache<T> {
    entries: BTreeMap<Box<[u8]>, Entry<T>>,
    /// Documents evicted while checked out; the active guard frees them on release.
    evicted: Vec<T>,
}

impl<T: Copy + PartialEq> DocCache<T> {
    /// An empty cache.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            entries: BTreeMap::new(),
            evicted: Vec::new(),
        }
    }

    /// Whether `key` is already cached.
    #[must_use]
    pub fn contains(&self, key: &[u8]) -> bool {
        self.entries.contains_key(key)
    }

    /// Inserts an idle pre-parsed document if `key` is not already present; otherwise returns `Some(doc)` to destroy.
    #[must_use = "duplicate documents must be destroyed"]
    pub fn insert_idle(&mut self, key: Box<[u8]>, doc: T, kind: DocKind) -> Option<T> {
        if self.entries.contains_key(&key) {
            return Some(doc);
        }
        self.entries.insert(
            key,
            Entry {
                doc,
                kind,
                in_use: false,
            },
        );
        None
    }

    /// Checks out a cached document if present and not currently in use.
    ///
    /// Checking out a `Style` entry as `DocKind::Page` promotes it so [`Self::clear_styles`] retains it.
    pub fn checkout(&mut self, key: &[u8], kind: DocKind) -> Checkout<T> {
        let Some(entry) = self.entries.get_mut(key) else {
            return Checkout::Miss;
        };
        if entry.in_use {
            return Checkout::Busy;
        }
        if kind == DocKind::Page {
            entry.kind = DocKind::Page;
        }
        entry.in_use = true;
        Checkout::Hit(entry.doc)
    }

    /// Stores a newly parsed document as checked out (`in_use = true`). Returns any replaced idle document to destroy.
    #[must_use = "replaced documents must be destroyed"]
    pub fn insert_checked_out(&mut self, key: Box<[u8]>, doc: T, kind: DocKind) -> Option<T> {
        let old = self.entries.insert(
            key,
            Entry {
                doc,
                kind,
                in_use: true,
            },
        )?;
        if old.in_use {
            self.evicted.push(old.doc);
            None
        } else {
            Some(old.doc)
        }
    }

    /// Marks a checked-out document as idle again, or returns it to destroy if it was evicted while in use.
    #[must_use = "evicted documents must be destroyed"]
    pub fn checkin(&mut self, key: &[u8], doc: T) -> Option<T> {
        if let Some(entry) = self.entries.get_mut(key)
            && entry.doc == doc
        {
            entry.in_use = false;
            return None;
        }
        if let Some(index) = self.evicted.iter().position(|&item| item == doc) {
            return Some(self.evicted.swap_remove(index));
        }
        None
    }

    /// Drops all style-only entries, keeping `DocKind::Page` entries intact.
    #[must_use = "dropped documents must be destroyed"]
    pub fn clear_styles(&mut self) -> Vec<T> {
        let mut to_destroy = Vec::new();
        let mut kept = BTreeMap::new();
        for (key, entry) in core::mem::take(&mut self.entries) {
            if entry.kind == DocKind::Style {
                if entry.in_use {
                    self.evicted.push(entry.doc);
                } else {
                    to_destroy.push(entry.doc);
                }
            } else {
                kept.insert(key, entry);
            }
        }
        self.entries = kept;
        to_destroy
    }

    /// Drops all entries. Idle documents are returned to destroy immediately; in-use ones are destroyed on checkin.
    #[must_use = "dropped documents must be destroyed"]
    pub fn clear(&mut self) -> Vec<T> {
        let mut to_destroy = Vec::new();
        for (_, entry) in core::mem::take(&mut self.entries) {
            if entry.in_use {
                self.evicted.push(entry.doc);
            } else {
                to_destroy.push(entry.doc);
            }
        }
        to_destroy
    }
}

impl<T: Copy + PartialEq> Default for DocCache<T> {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn checkout_blocks_reentrant_use_until_checkin() {
        let mut cache = DocCache::new();
        let key: Box<[u8]> = b"/MainUI;component/Pages/HotBar.xaml".as_slice().into();
        assert_eq!(cache.insert_checked_out(key.clone(), 1_u32, DocKind::Page), None);
        assert_eq!(
            cache.checkout(&key, DocKind::Page),
            Checkout::Busy,
            "in-use document must not be checked out twice"
        );
        assert_eq!(cache.checkin(&key, 1), None);
        assert_eq!(cache.checkout(&key, DocKind::Page), Checkout::Hit(1));
        assert_eq!(cache.checkout(&key, DocKind::Page), Checkout::Busy);
        assert_eq!(cache.checkin(&key, 1), None);
    }

    #[test]
    fn clear_defers_destroying_in_use_documents_until_checkin() {
        let mut cache = DocCache::new();
        let a: Box<[u8]> = b"a.xaml".as_slice().into();
        let b: Box<[u8]> = b"b.xaml".as_slice().into();
        assert_eq!(cache.insert_checked_out(a.clone(), 10_u32, DocKind::Page), None);
        assert_eq!(cache.checkin(&a, 10), None);
        assert_eq!(cache.insert_checked_out(b.clone(), 20_u32, DocKind::Page), None);

        // `a` is idle (destroyed immediately), `b` is still checked out (deferred).
        assert_eq!(cache.clear(), vec![10]);
        assert_eq!(cache.checkout(&a, DocKind::Page), Checkout::Miss);
        assert_eq!(cache.checkin(&b, 20), Some(20));
        assert_eq!(cache.checkin(&b, 20), None);
    }

    #[test]
    fn clear_styles_drops_only_style_docs_and_respects_page_promotion() {
        let mut cache = DocCache::new();
        let style_only: Box<[u8]> = b"Theme/DefaultShared.Styles.xaml".as_slice().into();
        let promoted: Box<[u8]> = b"/Core;component/Library/Tooltips.xaml".as_slice().into();
        let page: Box<[u8]> = b"/MainUI;component/Pages/HotBar.xaml".as_slice().into();

        assert_eq!(
            cache.insert_checked_out(style_only.clone(), 1_u32, DocKind::Style),
            None
        );
        assert_eq!(cache.checkin(&style_only, 1), None);
        assert_eq!(cache.insert_checked_out(promoted.clone(), 2_u32, DocKind::Style), None);
        assert_eq!(cache.checkin(&promoted, 2), None);
        assert_eq!(cache.checkout(&promoted, DocKind::Page), Checkout::Hit(2));
        assert_eq!(cache.checkin(&promoted, 2), None);
        assert_eq!(cache.insert_checked_out(page.clone(), 3_u32, DocKind::Page), None);
        assert_eq!(cache.checkin(&page, 3), None);

        assert_eq!(cache.clear_styles(), vec![1]);
        assert_eq!(cache.checkout(&style_only, DocKind::Style), Checkout::Miss);
        assert_eq!(cache.checkout(&promoted, DocKind::Page), Checkout::Hit(2));
        assert_eq!(cache.checkout(&page, DocKind::Page), Checkout::Hit(3));
    }
}
