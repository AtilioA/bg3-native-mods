//! To open a file, the game asks every pak for it and walks the pak's folder tree from the top each time. Files are
//! opened folder by folder, so this remembers which paks do not have the folders of the previous files.
//!
//! A new pak can get the address of an old one, so this only answers while the game goes through its list of paks, which
//! nothing can change meanwhile, and forgets everything when the list has changed.

use core::{ffi::c_void, slice};
use std::{
    cell::{Cell, RefCell},
    sync::atomic::{AtomicU64, AtomicUsize, Ordering},
};

use crate::{
    Game,
    clock::now,
    folders,
    patch::{self, Redirect},
};

/// `File* (Index*, const Path*, bool in_root, bool)`: the entry of a file in a pak, or null.
type FindFile = unsafe extern "system" fn(*const Index, *const Path, u8, u8) -> *mut c_void;
/// `Node* (const Tree*, const Path*)`: a file or folder in a tree, or null.
type FindNode = unsafe extern "system" fn(*const c_void, *const Path) -> *mut c_void;
/// `Result* (Pak*, Result*, const Path*, unused, i32)`: opens a file from a pak.
type OpenFile = unsafe extern "system" fn(usize, usize, usize, usize, usize) -> usize;
/// `void (Lock*)`: locks for writing.
type LockList = unsafe extern "system" fn(*mut c_void);

/// Folders each thread remembers.
const FOLDERS: usize = 8;
/// Milliseconds an answer counts.
const VALID: u64 = 1000;

static FIND_FILE_AT: AtomicUsize = AtomicUsize::new(0);
static FIND_NODE_AT: AtomicUsize = AtomicUsize::new(0);
static OPEN_FILE_AT: AtomicUsize = AtomicUsize::new(0);
static LOCK_LIST_AT: AtomicUsize = AtomicUsize::new(0);

/// How often the list of paks was locked for writing.
static CHANGES: AtomicU64 = AtomicU64::new(0);

/// The files of a pak.
#[repr(C)]
struct Index {
    tree: *const c_void,
    unused: [usize; 6],
    /// Not 0: the files are in another structure, and `tree` is not used.
    other: u8,
}

#[repr(C)]
struct Path {
    text: *const u8,
    length: i32,
}

/// The paks without a folder, in the order the game asks them.
struct Absent {
    folder: Vec<u8>,
    since: u64,
    changes: u64,
    /// Whether this is at least the second file in the folder. For a single file, remembering is not worth it.
    again: bool,
    /// The pak that was asked first.
    first: usize,
    trees: Vec<usize>,
    /// Where the next pak is expected in `trees`.
    next: usize,
}

thread_local! {
    /// The last one first.
    static ABSENT: RefCell<Vec<Absent>> = const { RefCell::new(Vec::new()) };
    /// Whether this thread is going through the list.
    static WALKING: Cell<bool> = const { Cell::new(false) };
}

impl Absent {
    fn has(&mut self, tree: usize) -> bool {
        self.again |= tree == self.first;
        let found = if self.trees.get(self.next) == Some(&tree) {
            Some(self.next)
        } else {
            self.trees.iter().position(|&other| other == tree)
        };
        if let Some(index) = found {
            self.next = index.wrapping_add(1);
        }
        found.is_some()
    }
}

/// # Safety
/// `game` must be verified.
pub(crate) unsafe fn install(game: &Game) -> Result<(), patch::Error> {
    let Game { base, build, .. } = *game;
    let lookup = build.lookup;
    FIND_FILE_AT.store(base.wrapping_add(lookup.find_file), Ordering::Relaxed);
    FIND_NODE_AT.store(base.wrapping_add(lookup.find_node), Ordering::Relaxed);
    OPEN_FILE_AT.store(base.wrapping_add(lookup.open_file), Ordering::Relaxed);
    LOCK_LIST_AT.store(base.wrapping_add(lookup.lock_list), Ordering::Relaxed);
    let call = |at: usize, expected: usize, replacement: usize| Redirect {
        at: base.wrapping_add(at),
        expected: base.wrapping_add(expected),
        replacement,
    };
    let [clear, add, remove] = lookup
        .lock_calls
        .map(|at| call(at, lookup.lock_list, lock_list as *const () as usize));
    let walk = call(lookup.walk_call, lookup.open_file, open_from_list as *const () as usize);
    let find = call(lookup.call, lookup.find_file, find as *const () as usize);
    let [exists, size] = lookup
        .direct_calls
        .map(|at| call(at, lookup.find_file, find_in_walk as *const () as usize));
    // SAFETY: same signatures (caller for the rest).
    unsafe { patch::redirect(&[clear, add, remove, walk, find, exists, size]) }
}

/// Changes when the list of paks may have changed. Stays the same while the list is locked for reading.
pub(crate) fn changes() -> u64 {
    CHANGES.load(Ordering::Acquire)
}

unsafe extern "system" fn lock_list(lock: *mut c_void) {
    let function = LOCK_LIST_AT.load(Ordering::Relaxed);
    // SAFETY: the game's own call.
    unsafe { function!(function => LockList)(lock) };
    // Nobody is going through the list now, and those who do later see the new number.
    CHANGES.fetch_add(1, Ordering::Release);
}

unsafe extern "system" fn open_from_list(pak: usize, result: usize, path: usize, third: usize, fourth: usize) -> usize {
    let function = OPEN_FILE_AT.load(Ordering::Relaxed);
    let before = WALKING.replace(true);
    // SAFETY: the game's own call.
    let opened = unsafe { function!(function => OpenFile)(pak, result, path, third, fourth) };
    WALKING.set(before);
    opened
}

unsafe extern "system" fn find_in_walk(index: *const Index, path: *const Path, in_root: u8, other: u8) -> *mut c_void {
    let before = WALKING.replace(true);
    // SAFETY: the game's own call.
    let found = unsafe { find(index, path, in_root, other) };
    WALKING.set(before);
    found
}

unsafe extern "system" fn find(index: *const Index, path: *const Path, in_root: u8, other: u8) -> *mut c_void {
    // SAFETY: the unmodified functions of the supported build.
    let (file, node) = unsafe {
        (
            function!(FIND_FILE_AT.load(Ordering::Relaxed) => FindFile),
            function!(FIND_NODE_AT.load(Ordering::Relaxed) => FindNode),
        )
    };
    if !WALKING.get() {
        // SAFETY: the original call.
        return unsafe { file(index, path, in_root, other) };
    }
    // SAFETY: the list is locked for reading while the game goes through it.
    if unsafe { folders::lacks(index.cast(), path.cast()) } {
        return core::ptr::null_mut();
    }
    // SAFETY: the game's own arguments.
    unsafe { find_with(index, path, in_root, other, file, node) }
}

/// # Safety
/// The arguments must be valid for `file`, and `node` must match it.
unsafe fn find_with(
    index: *const Index,
    path: *const Path,
    in_root: u8,
    other: u8,
    file: FindFile,
    node: FindNode,
) -> *mut c_void {
    // SAFETY: the original call.
    let ask = || unsafe { file(index, path, in_root, other) };
    // SAFETY: valid arguments (caller). A tree is only used if the pak has one.
    let (tree, folder) = unsafe {
        let (index, path) = (&*index, &*path);
        let length = usize::try_from(path.length).unwrap_or(0);
        if index.other != 0 || index.tree.is_null() || path.text.is_null() || length == 0 {
            return ask();
        }
        let text = slice::from_raw_parts(path.text, length);
        let Some(folder) = text
            .iter()
            .rposition(|&c| c == b'/')
            .and_then(|end| text.get(..end))
            .filter(|folder| !folder.is_empty())
        else {
            return ask();
        };
        (index.tree, folder)
    };
    let changes = CHANGES.load(Ordering::Relaxed);
    let known = ABSENT.with_borrow_mut(|absent| {
        let place = absent.iter().position(|absent| absent.folder == folder)?;
        absent.get_mut(..=place)?.rotate_right(1);
        let absent = absent.first_mut()?;
        (absent.changes == changes && now().wrapping_sub(absent.since) < VALID)
            .then(|| (absent.has(tree as usize), absent.again))
    });
    if let Some((true, _)) = known {
        return core::ptr::null_mut();
    }
    let found = ask();
    let Ok(length) = i32::try_from(folder.len()) else {
        return found;
    };
    let parent = Path {
        text: folder.as_ptr(),
        length,
    };
    // SAFETY: the same tree with a shorter path.
    let missing =
        found.is_null() && matches!(known, Some((_, true))) && unsafe { node(tree, &raw const parent) }.is_null();
    if missing || known.is_none() {
        ABSENT.with_borrow_mut(|absent| {
            if known.is_none() {
                absent.retain(|absent| absent.folder != folder);
                absent.truncate(FOLDERS.wrapping_sub(1));
                absent.insert(
                    0,
                    Absent {
                        folder: folder.to_vec(),
                        since: now(),
                        changes,
                        again: false,
                        first: tree as usize,
                        trees: Vec::new(),
                        next: 0,
                    },
                );
            }
            // Not simply the first: another native mod may have looked something up during `ask`.
            let ours = absent.iter_mut().find(|absent| absent.folder == folder);
            if let Some(absent) = ours.filter(|_| missing) {
                absent.trees.push(tree as usize);
                absent.next = absent.trees.len();
            }
        });
    }
    found
}

#[cfg(test)]
#[allow(clippy::arithmetic_side_effects, reason = "an overflow should fail the test")]
mod tests {
    use super::*;
    use std::{cell::Cell, collections::HashSet, ptr, thread, time::Duration};

    type Tree = HashSet<&'static str>;

    thread_local! {
        static WALKS: Cell<u32> = const { Cell::new(0) };
    }

    unsafe fn text(path: *const Path) -> String {
        // SAFETY: made by the test.
        unsafe {
            let path = &*path;
            String::from_utf8(slice::from_raw_parts(path.text, usize::try_from(path.length).unwrap()).to_vec()).unwrap()
        }
    }

    unsafe extern "system" fn node(tree: *const c_void, path: *const Path) -> *mut c_void {
        // SAFETY: made by the test.
        let (tree, path) = unsafe { (&*tree.cast::<Tree>(), text(path)) };
        let folder = format!("{path}/");
        let found = tree.iter().find(|file| **file == path || file.starts_with(&folder));
        found.map_or(ptr::null_mut(), |file| ptr::from_ref(*file).cast_mut().cast())
    }

    unsafe extern "system" fn file(index: *const Index, path: *const Path, _: u8, _: u8) -> *mut c_void {
        WALKS.set(WALKS.get().wrapping_add(1));
        // SAFETY: made by the test.
        unsafe {
            let tree = (*index).tree;
            if (*tree.cast::<Tree>()).contains(text(path).as_str()) {
                node(tree, path)
            } else {
                ptr::null_mut()
            }
        }
    }

    #[test]
    fn answers_like_the_game_and_walks_less() {
        let names = ["a/b/1", "a/b/2", "a/c/1", "a/b/c/1", "x", "a/2"];
        // Answers count for a second, in which Miri gets through a few paks only. These have each name as well.
        let trees: Vec<Tree> = (0..64_usize)
            .step_by(if cfg!(miri) { 9 } else { 1 })
            .map(|bits| {
                (0..6)
                    .filter(|bit| bits >> bit & 1 == 1)
                    .map(|bit| names[bit])
                    .collect()
            })
            .collect();
        let paks: Vec<Index> = trees
            .iter()
            .map(|tree| Index {
                tree: ptr::from_ref(tree).cast(),
                unused: [0; 6],
                other: 0,
            })
            .collect();
        let paths = [
            "a/b/1", "a/b/2", "a/b/3", "a/c/1", "a/c/2", "a/b/c/1", "a/b/1", "x", "y", "a/2", "q/r/s", "/z", "",
        ];
        for round in 0..3 {
            for name in paths {
                let path = Path {
                    text: name.as_ptr(),
                    length: i32::try_from(name.len()).unwrap(),
                };
                // The second round stops at the first hit, as the game does, and the third goes backwards.
                let mut order: Vec<_> = paks.iter().collect();
                if round == 2 {
                    order.reverse();
                }
                for pak in order {
                    // SAFETY: test data for the test's functions.
                    let (expected, actual) = unsafe {
                        (
                            (*pak.tree.cast::<Tree>()).contains(name),
                            !find_with(pak, &raw const path, 1, 0, file, node).is_null(),
                        )
                    };
                    assert_eq!(actual, expected, "{name}");
                    if round == 1 && actual {
                        break;
                    }
                }
            }
        }
        // The first file only marks the folder, and the second one finds the paks without it.
        WALKS.set(0);
        for name in ["n/n/1", "n/n/2", "n/n/3", "n/n/4"] {
            let path = Path {
                text: name.as_ptr(),
                length: 5,
            };
            for pak in &paks {
                // SAFETY: as above.
                assert!(unsafe { find_with(pak, &raw const path, 1, 0, file, node) }.is_null());
            }
        }
        assert_eq!(WALKS.get(), 2 * u32::try_from(paks.len()).unwrap());
        // Not a test of its own: `CHANGES` counts for all threads.
        forgets_after_a_while_or_a_change();
        remembers_only_while_the_list_is_locked();
    }

    fn forgets_after_a_while_or_a_change() {
        let mut tree = Tree::new();
        let ask = |tree: &Tree| {
            let index = Index {
                tree: ptr::from_ref(tree).cast(),
                unused: [0; 6],
                other: 0,
            };
            let path = Path {
                text: c"new/1".as_ptr().cast(),
                length: 5,
            };
            // SAFETY: test data for the test's functions.
            unsafe { !find_with(&raw const index, &raw const path, 1, 0, file, node).is_null() }
        };
        assert!(!ask(&tree));
        assert!(!ask(&tree));
        tree.insert("new/1");
        assert!(!ask(&tree), "remembered");
        thread::sleep(Duration::from_millis(VALID.wrapping_add(50)));
        assert!(ask(&tree));
        CHANGES.fetch_add(1, Ordering::Relaxed);
        let mut other = Tree::new();
        assert!(!ask(&other));
        assert!(!ask(&other));
        other.insert("new/1");
        assert!(!ask(&other), "remembered");
        CHANGES.fetch_add(1, Ordering::Relaxed);
        assert!(ask(&other), "the list of paks changed");
    }

    /// Looks the same path up twice, as `path`, in the pak whose address is `pak`.
    unsafe extern "system" fn open(pak: usize, result: usize, path: usize, _: usize, _: usize) -> usize {
        for _ in 0..2 {
            // SAFETY: test data for the test's functions.
            assert!(unsafe { find(pak as *const Index, path as *const Path, 1, 0) }.is_null());
        }
        result
    }

    unsafe extern "system" fn lock(count: *mut c_void) {
        // SAFETY: the counter of the test.
        unsafe { *count.cast::<u32>() += 1 };
    }

    fn remembers_only_while_the_list_is_locked() {
        FIND_FILE_AT.store(file as FindFile as usize, Ordering::Relaxed);
        FIND_NODE_AT.store(node as FindNode as usize, Ordering::Relaxed);
        OPEN_FILE_AT.store(open as OpenFile as usize, Ordering::Relaxed);
        LOCK_LIST_AT.store(lock as LockList as usize, Ordering::Relaxed);
        let tree = Tree::new();
        let index = Index {
            tree: ptr::from_ref(&tree).cast(),
            unused: [0; 6],
            other: 0,
        };
        let path = Path {
            text: c"hook/1".as_ptr().cast(),
            length: 6,
        };
        let (index, path) = (&raw const index, &raw const path);
        let walks = |ask: &dyn Fn()| {
            ask();
            assert!(!WALKING.get());
            WALKS.take()
        };
        WALKS.set(0);
        // SAFETY: test data for the test's functions.
        unsafe {
            let alone = || assert!(find(index, path, 1, 0).is_null());
            let walk = || assert!(find_in_walk(index, path, 1, 0).is_null());
            assert_eq!(
                walks(&|| assert_eq!(open_from_list(index as usize, 7, path as usize, 0, 0), 7)),
                2
            );
            assert_eq!(walks(&walk), 0, "remembered");
            assert_eq!(walks(&alone), 1, "a new pak could have the address now");
            let mut locks = 0_u32;
            let before = changes();
            lock_list((&raw mut locks).cast());
            assert_eq!((locks, changes()), (1, before + 1));
            assert_eq!(walks(&walk), 1, "the list may have changed");
        }
    }
}
