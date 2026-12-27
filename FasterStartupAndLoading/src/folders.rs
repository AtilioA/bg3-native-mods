//! Each mod has its own folders, such as `Public/<Mod>`, and usually one pak has them. To find a file or folder there,
//! the game still asks every pak, so with a thousand mods nearly all of the time goes to paks that cannot have it.
//!
//! This remembers for each such folder which paks have it, for all threads, and asks only those, in the game's order.
//! A pak without a folder has nothing inside it either.
//!
//! The game changes its list of paks and their contents only while the list is locked for writing. Whoever asks holds
//! that lock for reading, so an answer is right until `lookup` has seen the next lock for writing.

use core::{ffi::c_void, mem, ptr, slice};
use std::{
    cell::RefCell,
    collections::HashMap,
    sync::{
        Arc, LazyLock, OnceLock, PoisonError, RwLock,
        atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering},
    },
};

use crate::{
    game::{self, Build},
    lookup,
    patch::{self, Redirect, Splice},
};

/// `mov [rsp+8], rbx`, the start of both replaced functions.
const START: [u8; 5] = [0x48, 0x89, 0x5c, 0x24, 8];
/// What the entry of a deleted file starts with, in its lower 48 bits.
const DELETED: u64 = 0xbeef_dead_beef;
const ENTRY_START: u64 = 0xffff_ffff_ffff;

/// `Node* (const Tree*, const Path*)`: a file or folder in a tree, or null.
type FindNode = unsafe extern "system" fn(*const Tree, *const Path) -> *mut c_void;
/// `File* (const Index*, const Path*, bool in_root, bool)`: the entry of a file in a pak, or null.
type FindFile = unsafe extern "system" fn(*const Index, *const Path, u8, u8) -> *const u64;
/// `bool (const Index*, const Text*)`
type HasFolder = unsafe extern "system" fn(*const Index, *const Text) -> u8;
/// `void (const Index*, const Text*, ...)`: adds files in a folder to a list.
type List = unsafe extern "system" fn(*const Index, *const Text, usize, usize, usize);
/// `bool (const Pak*, const Path*)`
type HasFile = unsafe extern "system" fn(*const Pak, *const Path) -> u8;
type Lock = unsafe extern "system" fn(*mut c_void);

/// The game's text: up to 15 bytes in place, more behind a pointer.
#[repr(C)]
struct Text {
    place: [u8; 16],
    length: u32,
    capacity: u32,
}

#[repr(C)]
pub(crate) struct Path {
    pub(crate) text: *const u8,
    pub(crate) length: i32,
}

/// The files of a pak.
#[repr(C)]
pub(crate) struct Index {
    tree: *const Tree,
    unused: [usize; 6],
    /// Not 0: the files are in another structure, and `tree` is not used.
    other: u8,
}

#[repr(C)]
struct Tree {
    root: *const Root,
}

/// The folder a tree starts with. Paths begin with its name.
#[repr(C)]
struct Root {
    unused: [u8; 0x28],
    name: Text,
}

#[repr(C)]
struct Pak {
    unused: [usize; 8],
    index: *const Index,
}

/// The list of paks.
#[repr(C)]
struct Manager {
    unused: [usize; 2],
    paks: *const *const Pak,
    capacity: u32,
    count: u32,
    unused2: [u8; 0x70],
    lock: [usize; 1],
}

/// The paks that may have something in a folder.
struct Owners {
    /// In the game's order.
    ordered: Vec<usize>,
    sorted: Vec<usize>,
}

struct Known {
    changes: u64,
    /// The names that trees start with, usually one.
    roots: Vec<Box<[u8]>>,
    folders: HashMap<Box<[u8]>, Arc<Owners>>,
}

struct Last {
    changes: u64,
    folder: Vec<u8>,
    owners: Arc<Owners>,
}

static ON: AtomicBool = AtomicBool::new(false);
/// Ask the game as well and compare.
static CHECK: AtomicBool = AtomicBool::new(false);
static CHECKED: AtomicU64 = AtomicU64::new(0);
static WRONG: AtomicU64 = AtomicU64::new(0);

static BASE: AtomicUsize = AtomicUsize::new(0);
static ADDRS: OnceLock<(&'static game::Folders, &'static game::Lookup)> = OnceLock::new();
static KNOWN: LazyLock<RwLock<Known>> = LazyLock::new(|| {
    RwLock::new(Known {
        changes: u64::MAX,
        roots: Vec::new(),
        folders: HashMap::new(),
    })
});

thread_local! {
    /// The folder this thread asked for last: the game asks for one file in every pak.
    static LAST: RefCell<Option<Last>> = const { RefCell::new(None) };
}

impl Text {
    /// # Safety
    /// A text of the game.
    unsafe fn bytes(&self) -> &[u8] {
        let start = if self.capacity < 16 {
            self.place.as_ptr()
        } else {
            // SAFETY: then it starts with a pointer.
            unsafe { self.place.as_ptr().cast::<*const u8>().read_unaligned() }
        };
        if start.is_null() {
            return &[];
        }
        // SAFETY: that many bytes belong to the text (caller).
        unsafe { slice::from_raw_parts(start, self.length as usize) }
    }
}

impl Path {
    fn new(text: &[u8]) -> Option<Self> {
        Some(Self {
            text: text.as_ptr(),
            length: text.len().try_into().ok()?,
        })
    }

    /// # Safety
    /// A path of the game.
    unsafe fn bytes(&self) -> &[u8] {
        match usize::try_from(self.length) {
            // SAFETY: that many bytes belong to the path (caller).
            Ok(length) if length > 0 && !self.text.is_null() => unsafe { slice::from_raw_parts(self.text, length) },
            _ => &[],
        }
    }
}

impl Manager {
    /// The files of all paks, in the game's order.
    ///
    /// # Safety
    /// The list must be locked.
    unsafe fn indexes(&self) -> impl Iterator<Item = *const Index> {
        let paks = if self.paks.is_null() {
            &[]
        } else {
            // SAFETY: the list has that many entries (caller).
            unsafe { slice::from_raw_parts(self.paks, self.count as usize) }
        };
        // SAFETY: entries are paks; the game reads them without a check too.
        paks.iter()
            .map(|&pak| unsafe { (*pak).index })
            .filter(|index| !index.is_null())
    }
}

/// The part of a path that decides: two folders after the start, such as `Public/<Mod>`, or three in `Generated`. If
/// the path is shorter, nothing is gained.
fn folder<'a>(path: &'a [u8], roots: &[Box<[u8]>]) -> Option<&'a [u8]> {
    let inside = roots.iter().find_map(|root| {
        let start = root.len();
        (path.starts_with(root) && path.get(start) == Some(&b'/')).then_some(start)
    })?;
    let rest = path.get(inside.checked_add(1)?..)?;
    let skipped = usize::from(rest.starts_with(b"Generated/"));
    let mut slashes = rest.iter().enumerate().filter(|&(_, &c)| c == b'/').map(|(at, _)| at);
    slashes.nth(skipped)?;
    let end = slashes.next().unwrap_or(rest.len());
    path.get(..inside.checked_add(1)?.checked_add(end)?)
}

/// The paks that may have the path. `None`: ask all.
///
/// # Safety
/// The list of `manager` must be locked, and `node` must match its trees.
unsafe fn owners(manager: *const Manager, path: &[u8], changes: u64, node: FindNode) -> Option<Arc<Owners>> {
    let last = LAST.with_borrow(|last| {
        let last = last.as_ref().filter(|last| last.changes == changes)?;
        (path.starts_with(&last.folder) && matches!(path.get(last.folder.len()), None | Some(b'/')))
            .then(|| Arc::clone(&last.owners))
    });
    if last.is_some() {
        return last;
    }
    let mut known = KNOWN.read().unwrap_or_else(PoisonError::into_inner);
    if known.changes != changes {
        drop(known);
        let mut new = KNOWN.write().unwrap_or_else(PoisonError::into_inner);
        if new.changes != changes {
            // SAFETY: the list is locked (caller).
            new.roots = unsafe { roots(manager) };
            new.folders.clear();
            new.changes = changes;
        }
        drop(new);
        known = KNOWN.read().unwrap_or_else(PoisonError::into_inner);
    }
    let folder = folder(path, &known.roots)?;
    let found = known.folders.get(folder).map(Arc::clone);
    drop(known);
    let owners = if let Some(owners) = found {
        owners
    } else {
        // Without our lock, so other threads go on. Two of them may do the same work, with the same result.
        // SAFETY: as here.
        let owners = Arc::new(unsafe { ask_all(manager, folder, node) }?);
        let mut known = KNOWN.write().unwrap_or_else(PoisonError::into_inner);
        known.folders.insert(folder.into(), Arc::clone(&owners));
        drop(known);
        owners
    };
    LAST.set(Some(Last {
        changes,
        folder: folder.to_vec(),
        owners: Arc::clone(&owners),
    }));
    Some(owners)
}

/// # Safety
/// The list of `manager` must be locked.
unsafe fn roots(manager: *const Manager) -> Vec<Box<[u8]>> {
    let mut roots: Vec<Box<[u8]>> = Vec::new();
    // SAFETY: locked (caller), so its paks stay.
    for index in unsafe { (*manager).indexes() } {
        // SAFETY: as above.
        if let Some(name) = unsafe { root(index) }
            && !name.is_empty()
            && !roots.iter().any(|root| **root == *name)
        {
            roots.push(name.into());
        }
    }
    roots
}

/// The name a pak's tree starts with, if the pak has a tree.
///
/// # Safety
/// `index` must be of a pak in the locked list.
unsafe fn root<'a>(index: *const Index) -> Option<&'a [u8]> {
    // SAFETY: the game's own data (caller).
    unsafe {
        let index = &*index;
        if index.other != 0 || index.tree.is_null() || (*index.tree).root.is_null() {
            return None;
        }
        Some((*(*index.tree).root).name.bytes())
    }
}

/// # Safety
/// As [`owners`].
unsafe fn ask_all(manager: *const Manager, folder: &[u8], node: FindNode) -> Option<Owners> {
    let path = Path::new(folder)?;
    let mut ordered = Vec::new();
    // SAFETY: the list is locked (caller), so its paks stay.
    unsafe {
        for index in (*manager).indexes() {
            let may_have = if (*index).other != 0 {
                true
            } else if let Some(root) = root(index) {
                // The game takes the name of the root off the path. It would not do that for a shorter folder.
                root.len() > folder.len() || !node((*index).tree, &raw const path).is_null()
            } else {
                false
            };
            if may_have {
                ordered.push(index as usize);
            }
        }
    }
    let mut sorted = ordered.clone();
    sorted.sort_unstable();
    Some(Owners { ordered, sorted })
}

fn address(at: usize) -> usize {
    BASE.load(Ordering::Relaxed).wrapping_add(at)
}

fn addrs() -> (&'static game::Folders, &'static game::Lookup) {
    ADDRS
        .get()
        .copied()
        .unwrap_or((&game::DX11.folders, &game::DX11.lookup))
}

/// # Safety
/// After [`install`].
unsafe fn manager() -> *const Manager {
    // SAFETY: the game's own pointer, set before anything asks for a file.
    unsafe { ptr::read(address(addrs().0.manager) as *const *const Manager) }
}

fn node() -> FindNode {
    // SAFETY: a function of the supported build.
    unsafe { mem::transmute::<usize, FindNode>(address(addrs().1.find_node)) }
}

fn compare(same: bool, path: &[u8]) {
    let checked = CHECKED.fetch_add(1, Ordering::Relaxed).wrapping_add(1);
    if !same && WRONG.fetch_add(1, Ordering::Relaxed) < 50 {
        crate::log(format_args!("pak_folders: WRONG for {}", String::from_utf8_lossy(path)));
    }
    if checked.is_power_of_two() && checked >= 1 << 16 {
        let wrong = WRONG.load(Ordering::Relaxed);
        crate::log(format_args!("pak_folders: {checked} answers checked, {wrong} wrong"));
    }
}

/// Whether a pak has nothing at this path for sure. `false` also means that nobody knows.
///
/// # Safety
/// `index` must be of a pak in the game's list, which must be locked.
pub(crate) unsafe fn lacks(index: *const Index, path: *const Path) -> bool {
    if !ON.load(Ordering::Relaxed) || index.is_null() {
        return false;
    }
    // SAFETY: valid pointers (caller).
    unsafe { lacks_text(index, (*path).bytes()) }
}

/// # Safety
/// As [`lacks`].
unsafe fn lacks_text(index: *const Index, path: &[u8]) -> bool {
    // SAFETY: the list is locked (caller).
    let Some(owners) = (unsafe { owners(manager(), path, lookup::changes(), node()) }) else {
        return false;
    };
    let lacks = owners.sorted.binary_search(&(index as usize)).is_err();
    if lacks
        && CHECK.load(Ordering::Relaxed)
        && let Some(whole) = Path::new(path)
    {
        // SAFETY: as above; a pak without a tree has nothing.
        let same = unsafe { (*index).tree.is_null() || node()((*index).tree, &raw const whole).is_null() };
        compare(same, path);
    }
    lacks
}

/// Asks the paks that may have `path`, or all, in the game's order and with the list locked. The first answer counts.
///
/// # Safety
/// After [`install`]. `ask` must be fine with any pak of the list.
unsafe fn first(path: &[u8], ask: impl Fn(*const Index) -> Option<bool>) -> bool {
    let folders = addrs().0;
    // SAFETY: what the replaced functions do.
    unsafe {
        let manager = manager();
        let lock = (&raw const (*manager).lock).cast_mut().cast::<c_void>();
        mem::transmute::<usize, Lock>(address(folders.lock))(lock);
        let answer = match owners(manager, path, lookup::changes(), node()) {
            Some(owners) => {
                let answer = owners.ordered.iter().find_map(|&index| ask(index as *const Index));
                if CHECK.load(Ordering::Relaxed) {
                    compare((*manager).indexes().find_map(&ask) == answer, path);
                }
                answer
            }
            None => (*manager).indexes().find_map(&ask),
        };
        let unlock = ptr::read(address(folders.unlock) as *const usize);
        mem::transmute::<usize, Lock>(unlock)(lock);
        answer.unwrap_or(false)
    }
}

/// Whether a file is in any pak, and not deleted by the first that knows it.
unsafe extern "system" fn has_file(path: *const Text) -> u8 {
    // SAFETY: the game's own arguments and functions.
    unsafe {
        let text = (*path).bytes();
        let find = mem::transmute::<usize, FindFile>(address(addrs().1.find_file));
        let Some(path) = Path::new(text) else { return 0 };
        first(text, |index| {
            let entry = find(index, &raw const path, 1, 0);
            (!entry.is_null()).then(|| entry.read_unaligned() & ENTRY_START != DELETED)
        })
        .into()
    }
}

/// Whether a folder is in any pak.
unsafe extern "system" fn has_folder(path: *const Text) -> u8 {
    // SAFETY: as above.
    unsafe {
        let has = mem::transmute::<usize, HasFolder>(address(addrs().0.has_folder));
        first((*path).bytes(), |index| (has(index, path) != 0).then_some(true)).into()
    }
}

/// # Safety
/// The game's own call for a pak in the locked list.
unsafe fn list(original: usize, index: *const Index, path: *const Text, more: [usize; 3]) {
    // SAFETY: as here.
    unsafe {
        if !lacks_text(index, (*path).bytes()) {
            let [a, b, c] = more;
            mem::transmute::<usize, List>(address(original))(index, path, a, b, c);
        }
    }
}

unsafe extern "system" fn list_files(index: *const Index, path: *const Text, a: usize, b: usize, c: usize) {
    // SAFETY: the game's own call.
    unsafe { list(addrs().0.lists[0].1, index, path, [a, b, c]) }
}

unsafe extern "system" fn list_some_files(index: *const Index, path: *const Text, a: usize, b: usize, c: usize) {
    // SAFETY: the game's own call.
    unsafe { list(addrs().0.lists[1].1, index, path, [a, b, c]) }
}

unsafe extern "system" fn pak_has_file(pak: *const Pak, path: *const Path) -> u8 {
    // SAFETY: the game's own call, with the list locked.
    unsafe {
        if lacks((*pak).index, path) {
            return 0;
        }
        mem::transmute::<usize, HasFile>(address(addrs().0.in_pak.1))(pak, path)
    }
}

/// Needs `lookup`, which counts changes of the list.
///
/// # Safety
/// `base` must be the executable matching `build`, and its code must not have started.
pub(crate) unsafe fn install(base: usize, build: &'static Build, check: bool) -> Result<(), patch::Error> {
    BASE.store(base, Ordering::Relaxed);
    let folders = &build.folders;
    let _ = ADDRS.set((folders, &build.lookup));
    let call = |(at, function): (usize, usize), replacement: usize| Redirect {
        at: base.wrapping_add(at),
        expected: base.wrapping_add(function),
        replacement,
    };
    let start = |at: usize, function: usize| {
        let mut code = Vec::new();
        patch::jump(&mut code, function);
        Splice {
            at: base.wrapping_add(at),
            expected: &START,
            code,
        }
    };
    // SAFETY: same signatures, and nothing after the replaced first instruction runs (caller for the rest).
    unsafe {
        patch::both(
            &[
                call(folders.lists[0], list_files as *const () as usize),
                call(folders.lists[1], list_some_files as *const () as usize),
                call(folders.in_pak, pak_has_file as *const () as usize),
            ],
            &[
                start(folders.file, has_file as *const () as usize),
                start(folders.folder, has_folder as *const () as usize),
            ],
        )?;
    }
    CHECK.store(check, Ordering::Relaxed);
    ON.store(true, Ordering::Relaxed);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    const ROOT: &str = "C:/Game/Data";

    #[repr(C)]
    struct TestTree {
        tree: Tree,
        files: Vec<&'static str>,
    }

    thread_local! {
        static ASKED: Cell<usize> = const { Cell::new(0) };
    }

    fn text(value: &str) -> Text {
        let mut place = [0; 16];
        place[..8].copy_from_slice(&(value.as_ptr() as usize).to_le_bytes());
        Text {
            place,
            length: value.len().try_into().unwrap(),
            capacity: 16,
        }
    }

    /// As the game: takes the root off, then goes folder by folder.
    unsafe extern "system" fn find(tree: *const Tree, path: *const Path) -> *mut c_void {
        ASKED.set(ASKED.get().wrapping_add(1));
        // SAFETY: made by the test.
        let (tree, path) = unsafe { (&*tree.cast::<TestTree>(), (*path).bytes()) };
        let path = std::str::from_utf8(path).unwrap();
        let path = path.strip_prefix(ROOT).map_or(path, |rest| rest.get(1..).unwrap_or(""));
        let inside = format!("{path}/");
        let found = tree
            .files
            .iter()
            .find(|file| **file == path || file.starts_with(&inside));
        found.map_or(ptr::null_mut(), |file| ptr::from_ref(file).cast_mut().cast())
    }

    fn with_paks(contents: &[(&[&'static str], u8)], test: impl FnOnce(&Manager)) {
        let root = Root {
            unused: [0; 0x28],
            name: text(ROOT),
        };
        let trees: Vec<TestTree> = contents
            .iter()
            .map(|(files, _)| TestTree {
                tree: Tree { root: &raw const root },
                files: files.to_vec(),
            })
            .collect();
        let indexes: Vec<Index> = trees
            .iter()
            .zip(contents)
            .map(|(tree, &(_, other))| Index {
                tree: ptr::from_ref(tree).cast(),
                unused: [0; 6],
                other,
            })
            .collect();
        let paks: Vec<Pak> = indexes.iter().map(|index| Pak { unused: [0; 8], index }).collect();
        let list: Vec<*const Pak> = paks.iter().map(ptr::from_ref).collect();
        test(&Manager {
            unused: [0; 2],
            paks: list.as_ptr(),
            capacity: 0,
            count: list.len().try_into().unwrap(),
            unused2: [0; 0x70],
            lock: [0],
        });
    }

    #[test]
    fn layouts_match_the_game() {
        assert_eq!(mem::offset_of!(Manager, paks), 0x10);
        assert_eq!(mem::offset_of!(Manager, count), 0x1c);
        assert_eq!(mem::offset_of!(Manager, lock), 0x90);
        assert_eq!(mem::offset_of!(Pak, index), 0x40);
        assert_eq!(mem::offset_of!(Index, other), 0x38);
        assert_eq!(mem::offset_of!(Root, name), 0x28);
        assert_eq!(mem::offset_of!(Text, length), 0x10);
        assert_eq!(mem::offset_of!(Text, capacity), 0x14);
    }

    #[test]
    fn cuts_paths_after_the_mod() {
        let roots = [Box::from(ROOT.as_bytes())];
        let cut = |path: &'static str| {
            let path = format!("{ROOT}{path}");
            folder(path.as_bytes(), &roots).map(|found| String::from_utf8_lossy(&found[ROOT.len()..]).into_owned())
        };
        assert_eq!(cut("/Public/A/Races/Races.lsx").as_deref(), Some("/Public/A"));
        assert_eq!(cut("/Public/A/").as_deref(), Some("/Public/A"));
        assert_eq!(cut("/Public/A").as_deref(), Some("/Public/A"));
        assert_eq!(cut("/Generated/Public/A/x").as_deref(), Some("/Generated/Public/A"));
        assert_eq!(cut("/Generated/Public"), None);
        assert_eq!(cut("/Public"), None);
        assert_eq!(cut("/"), None);
        assert_eq!(cut(""), None);
        assert_eq!(cut("2/Public/A/x"), None, "another folder that starts alike");
        assert_eq!(folder(b"Public/A/x", &roots), None);
    }

    /// The only test that uses `KNOWN`: tests run at the same time.
    #[test]
    fn answers_like_all_paks_and_asks_fewer() {
        let contents: [(&[&'static str], u8); 6] = [
            (&["Public/A/x", "Public/A/f/y"], 0),
            (&["Public/B/x", "Mods/B/meta.lsx"], 0),
            (&["Public/AB/x", "Generated/Public/A/t"], 0),
            (&["Public/A/x"], 0),
            (&[], 0),
            (&["Public/Z/x"], 1),
        ];
        let paths = [
            "Public/A/x",
            "Public/A/f/y",
            "Public/A/f",
            "Public/A",
            "Public/A/missing",
            "Public/AB/x",
            "Public/AB",
            "Public/B/x",
            "Mods/B/meta.lsx",
            "Mods/A/meta.lsx",
            "Generated/Public/A/t",
            "Generated/Public/B/t",
            "Public/None/x",
        ];
        with_paks(&contents, |manager| {
            for changes in 0..2 {
                for path in paths {
                    let whole = format!("{ROOT}/{path}");
                    let path = Path::new(whole.as_bytes()).unwrap();
                    // SAFETY: test data for the test's function.
                    unsafe {
                        let owners = owners(manager, whole.as_bytes(), changes, find).unwrap();
                        let expected: Vec<usize> = (*manager)
                            .indexes()
                            .filter(|&index| (*index).other == 0 && !find((*index).tree, &raw const path).is_null())
                            .map(|index| index as usize)
                            .collect();
                        let actual: Vec<usize> = owners
                            .ordered
                            .iter()
                            .copied()
                            .filter(|&index| {
                                let index = index as *const Index;
                                (*index).other == 0 && !find((*index).tree, &raw const path).is_null()
                            })
                            .collect();
                        assert_eq!(actual, expected, "{whole}");
                        assert!(
                            owners
                                .ordered
                                .iter()
                                .any(|&index| (*(index as *const Index)).other == 1)
                        );
                        assert!(owners.sorted.is_sorted() && owners.sorted.len() == owners.ordered.len());
                    }
                }
                // Known by now, whichever thread or file it was.
                ASKED.set(0);
                for path in paths {
                    let whole = format!("{ROOT}/{path}");
                    // SAFETY: as above.
                    assert!(unsafe { owners(manager, whole.as_bytes(), changes, find) }.is_some());
                }
                assert_eq!(ASKED.get(), 0);
            }
        });
        // Other paks, at other or the same addresses: only the number of changes tells.
        with_paks(&[(&["Public/New/x"], 0), (&["Public/A/x"], 0)], |manager| {
            // SAFETY: as above.
            let owners = |path: &str| unsafe { owners(manager, format!("{ROOT}/{path}").as_bytes(), 2, find) }.unwrap();
            assert_eq!(owners("Public/New/x").ordered.len(), 1);
            assert_eq!(owners("Public/A/x").ordered.len(), 1);
            assert_eq!(owners("Public/B/x").ordered.len(), 0);
        });
    }
}
