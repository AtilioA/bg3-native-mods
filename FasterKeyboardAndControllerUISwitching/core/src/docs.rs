//! Which parsed documents are kept, and when each one is destroyed.

use std::collections::BTreeMap;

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
#[allow(clippy::arithmetic_side_effects, reason = "an overflow should fail the test")]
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

    /// Runs every sequence of a few steps on two files. Each step is what one hook does with the cache.
    #[test]
    fn every_document_is_destroyed_once_and_never_while_in_use() {
        const STEPS: u32 = if cfg!(miri) { 3 } else { 6 };
        const ACTIONS: u32 = 9;
        for sequence in 0..ACTIONS.pow(STEPS) {
            let mut cache = DocCache::new();
            let (mut created, mut alive, mut frames) = (0_u32, Vec::new(), Vec::new());
            let destroy = |doc: u32, alive: &mut Vec<u32>, frames: &[(&[u8], u32)]| {
                assert!(
                    frames.iter().all(|&(_, used)| used != doc),
                    "destroyed in use, {sequence}"
                );
                let at = alive.iter().position(|&known| known == doc);
                alive.swap_remove(at.unwrap_or_else(|| panic!("destroyed twice, {sequence}")));
            };
            for step in 0..STEPS {
                let action = sequence / ACTIONS.pow(step) % ACTIONS;
                let key: &[u8] = if action.is_multiple_of(2) { b"a" } else { b"b" };
                let mut dropped = Vec::new();
                match action {
                    0..4 => {
                        let kind = if action < 2 { DocKind::Style } else { DocKind::Page };
                        match cache.checkout(key, kind) {
                            Checkout::Hit(doc) => {
                                assert!(alive.contains(&doc), "gave out a destroyed document, {sequence}");
                                assert!(frames.iter().all(|&(_, used)| used != doc), "used twice, {sequence}");
                                frames.push((key, doc));
                            }
                            Checkout::Busy => assert!(frames.iter().any(|&(used, _)| used == key)),
                            Checkout::Miss => {
                                created += 1;
                                alive.push(created);
                                dropped.extend(cache.insert_checked_out(key.into(), created, kind));
                                frames.push((key, created));
                            }
                        }
                    }
                    4 | 5 => {
                        created += 1;
                        alive.push(created);
                        dropped.extend(cache.insert_idle(key.into(), created, DocKind::Style));
                    }
                    6 => dropped = cache.clear(),
                    7 => dropped = cache.clear_styles(),
                    _ => {
                        if let Some((key, doc)) = frames.pop() {
                            dropped.extend(cache.checkin(key, doc));
                        }
                    }
                }
                for doc in dropped {
                    destroy(doc, &mut alive, &frames);
                }
            }
            while let Some((key, doc)) = frames.pop() {
                if let Some(doc) = cache.checkin(key, doc) {
                    destroy(doc, &mut alive, &frames);
                }
            }
            for doc in cache.clear() {
                destroy(doc, &mut alive, &frames);
            }
            assert!(alive.is_empty(), "never destroyed: {alive:?}, {sequence}");
        }
    }
}
