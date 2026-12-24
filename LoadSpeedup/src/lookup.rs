//! To open a file, the game asks every pak for it and walks the pak's folder tree from the top each time. Files are
//! opened folder by folder, so this remembers which paks do not have the folder of the previous file.

use core::{ffi::c_void, mem, slice};
use std::{
    cell::RefCell,
    sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering},
};

use windows_sys::Win32::System::SystemInformation::GetTickCount64;

use crate::patch::{self, Redirect};

/// `File* (Index*, const Path*, bool in_root, bool)`: the entry of a file in a pak, or null.
type FindFile = unsafe extern "system" fn(*const Index, *const Path, u8, u8) -> *mut c_void;
/// `Node* (const Tree*, const Path*)`: a file or folder in a tree, or null.
type FindNode = unsafe extern "system" fn(*const c_void, *const Path) -> *mut c_void;

const FIND_FILE: usize = 0x418_01b0;
const FIND_NODE: usize = 0x418_3730;
/// The call for one pak, inside the function that opens a file from it.
const CALL: usize = 0x414_10ac;
/// Milliseconds an answer counts. Paks are only added or removed while the game starts or changes its mods.
const VALID: u64 = 1000;

static BASE: AtomicUsize = AtomicUsize::new(0);
/// Ask the game anyway and compare.
static CHECK: AtomicBool = AtomicBool::new(false);
static ASKED: AtomicU64 = AtomicU64::new(0);
static ANSWERED: AtomicU64 = AtomicU64::new(0);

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

/// The paks without the folder of the last file, in the order the game asks them.
struct Absent {
    folder: Vec<u8>,
    since: u64,
    /// Whether this is at least the second file in the folder. For a single file, remembering is not worth it.
    again: bool,
    /// The pak that was asked first.
    first: usize,
    trees: Vec<usize>,
    /// Where the next pak is expected in `trees`.
    next: usize,
}

thread_local! {
    static ABSENT: RefCell<Option<Absent>> = const { RefCell::new(None) };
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

/// Cheap, and precise enough: this runs for every pak and every file.
fn now() -> u64 {
    // SAFETY: only reads the time.
    unsafe { GetTickCount64() }
}

/// # Safety
/// `base` must be the supported executable, and its code must not have started.
pub(crate) unsafe fn install(base: usize, check: bool) -> Result<(), patch::Error> {
    BASE.store(base, Ordering::Relaxed);
    CHECK.store(check, Ordering::Relaxed);
    // SAFETY: same signature (caller for the rest).
    unsafe {
        patch::redirect(&[Redirect {
            at: base.wrapping_add(CALL),
            expected: base.wrapping_add(FIND_FILE),
            replacement: find as *const () as usize,
        }])
    }
}

unsafe extern "system" fn find(index: *const Index, path: *const Path, in_root: u8, other: u8) -> *mut c_void {
    let base = BASE.load(Ordering::Relaxed);
    // SAFETY: the unmodified functions of the supported build.
    let (file, node) = unsafe {
        (
            mem::transmute::<usize, FindFile>(base.wrapping_add(FIND_FILE)),
            mem::transmute::<usize, FindNode>(base.wrapping_add(FIND_NODE)),
        )
    };
    let asked = ASKED.fetch_add(1, Ordering::Relaxed).wrapping_add(1);
    if asked.is_power_of_two() && asked >= 0x1_0000 {
        let answered = ANSWERED.load(Ordering::Relaxed);
        crate::log(format_args!(
            "pak_lookup: {asked} asked, {answered} answered from memory"
        ));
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
    let known = ABSENT.with_borrow_mut(|absent| {
        absent
            .as_mut()
            .filter(|absent| absent.folder == folder && now().wrapping_sub(absent.since) < VALID)
            .map(|absent| (absent.has(tree as usize), absent.again))
    });
    if let Some((true, _)) = known {
        ANSWERED.fetch_add(1, Ordering::Relaxed);
        if CHECK.load(Ordering::Relaxed) {
            let found = ask();
            if !found.is_null() {
                let folder = String::from_utf8_lossy(folder);
                crate::log(format_args!("pak_lookup: WRONG for a file in {folder}"));
            }
            return found;
        }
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
                *absent = Some(Absent {
                    folder: folder.to_vec(),
                    since: now(),
                    again: false,
                    first: tree as usize,
                    trees: Vec::new(),
                    next: 0,
                });
            }
            if let Some(absent) = absent.as_mut().filter(|_| missing) {
                absent.trees.push(tree as usize);
                absent.next = absent.trees.len();
            }
        });
    }
    found
}

#[cfg(test)]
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
        let trees: Vec<Tree> = (0..64_usize)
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
        assert_eq!(WALKS.get(), 128);
    }

    #[test]
    fn forgets_after_a_while() {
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
    }
}
