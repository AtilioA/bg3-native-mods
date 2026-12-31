//! Each mod has its own folders, such as `Public/<Mod>`, and usually one pak has them. To find a file or folder there,
//! the game still asks every pak, so with a thousand mods nearly all of the time goes to paks that cannot have it.
//!
//! This remembers for each such folder which paks have it, for all threads, and asks only those, in the game's order.
//! A pak without a folder has nothing inside it either.
//!
//! The game changes its list of paks and their contents only while the list is locked for writing. Whoever asks holds
//! that lock for reading, so an answer is right until `lookup` has seen the next lock for writing.
//!
//! Where the game itself goes through the list, `install_loops` gives it a list with only these paks.

use core::{cmp, ffi::c_void, ops, ptr, slice};
use std::{
    cell::RefCell,
    collections::HashMap,
    sync::{
        Arc, LazyLock, OnceLock, PoisonError, RwLock,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
};

use mod_core::paths::mod_folder;

use crate::{
    Game, game, lookup,
    patch::{self, Redirect, Splice},
};

/// `mov [rsp+8], rbx`, the start of both replaced functions.
const START: [u8; 5] = [0x48, 0x89, 0x5c, 0x24, 8];
/// What the entry of a deleted file starts with, in its lower 48 bits.
const DELETED: u64 = 0xbeef_dead_beef;
const ENTRY_START: u64 = 0xffff_ffff_ffff;

/// `Node* (const Tree*, const Path*)`: a file or folder in a tree, or null.
type FindNode = unsafe extern "system" fn(*const Tree, *const Path) -> *mut c_void;
type Hash = unsafe extern "system" fn(*const Path) -> u64;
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
    /// The first one, or the text itself.
    place: [*const u8; 2],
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

/// A folder in a tree. The game finds it by the hash of its name.
#[repr(C)]
struct Folder {
    name: u64,
    inside: *const *const Folder,
    capacity: u32,
    count: u32,
}

/// The folder a tree starts with. Paths begin with its name.
#[repr(C)]
struct Root {
    folder: Folder,
    unused: [u8; 0x10],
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
    /// The paks of `ordered`.
    #[cfg_attr(not(test), expect(dead_code, reason = "keeps the memory of `range`"))]
    paks: Vec<*const Pak>,
    /// Start and end of `paks`, for the game's loops.
    range: [*const *const Pak; 2],
}

// SAFETY: the pointers are only used while the game's list is locked, which keeps its paks. `range` is about `paks`,
// which never changes.
unsafe impl Send for Owners {}
// SAFETY: as above.
unsafe impl Sync for Owners {}

struct Known {
    changes: u64,
    /// The names that trees start with, the most common first. Usually one, and another for a save that is being loaded.
    roots: Vec<Box<[u8]>>,
    folders: HashMap<Box<[u8]>, Arc<Owners>>,
    /// What all paks have, once a folder needs it.
    contents: OnceLock<Arc<Contents>>,
}

/// The folders in all paks that can decide, by the hashes of their names.
struct Contents {
    root: Box<[u8]>,
    /// All paks that have a list of files, in the game's order, as `Pak` and `Index`.
    paks: Vec<(usize, usize)>,
    /// Paks without a tree, or with one that starts with another name. They are always asked.
    unclear: Vec<usize>,
    /// Which of `paks` have a folder. The third name is 0 for folders outside of `Generated`.
    folders: HashMap<[u64; 3], Vec<usize>>,
}

/// The game's functions for trees.
#[derive(Clone, Copy)]
struct Trees {
    find: FindNode,
    hash: Hash,
}

struct Last {
    changes: u64,
    folder: Vec<u8>,
    owners: Arc<Owners>,
}

const GENERATED: &[u8] = b"Generated";

static ON: AtomicBool = AtomicBool::new(false);
/// Go through all paks once, instead of asking each about every folder.
static CONTENTS: AtomicBool = AtomicBool::new(false);

static BASE: AtomicUsize = AtomicUsize::new(0);
static ADDRS: OnceLock<(&'static game::Folders, &'static game::Lookup)> = OnceLock::new();
static KNOWN: LazyLock<RwLock<Known>> = LazyLock::new(|| {
    RwLock::new(Known {
        changes: u64::MAX,
        roots: Vec::new(),
        folders: HashMap::new(),
        contents: OnceLock::new(),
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
            self.place.as_ptr().cast()
        } else {
            self.place[0]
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
        // SAFETY: as here.
        unsafe { self.with_files() }.map(|(_, index)| index)
    }

    /// The paks that have a list of files, in the game's order.
    ///
    /// # Safety
    /// As `indexes`.
    unsafe fn with_files(&self) -> impl Iterator<Item = (*const Pak, *const Index)> {
        let paks = if self.paks.is_null() {
            &[]
        } else {
            // SAFETY: the list has that many entries (caller).
            unsafe { slice::from_raw_parts(self.paks, self.count as usize) }
        };
        // SAFETY: entries are paks; the game reads them without a check too.
        paks.iter()
            .map(|&pak| unsafe { (pak, (*pak).index) })
            .filter(|(_, index)| !index.is_null())
    }
}

/// The paks that may have the path. `None`: ask all.
///
/// # Safety
/// The list of `manager` must be locked, and `trees` must match its trees.
unsafe fn owners(manager: *const Manager, path: &[u8], changes: u64, trees: Trees) -> Option<Arc<Owners>> {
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
            new.contents = OnceLock::new();
            new.folders.clear();
            new.changes = changes;
        }
        drop(new);
        known = KNOWN.read().unwrap_or_else(PoisonError::into_inner);
    }
    let folder = mod_folder(path, &known.roots)?;
    let found = known.folders.get(folder).map(Arc::clone);
    let contents = match known.roots.first() {
        Some(root) if found.is_none() && CONTENTS.load(Ordering::Relaxed) => {
            // SAFETY: the list is locked (caller).
            let new = || Arc::new(unsafe { contents(manager, root, trees.hash) });
            Some(Arc::clone(known.contents.get_or_init(new)))
        }
        _ => None,
    };
    drop(known);
    let owners = if let Some(owners) = found {
        owners
    } else {
        // Without our lock, so other threads go on. Two of them may do the same work, with the same result.
        // SAFETY: as here.
        let owners = unsafe {
            match contents.and_then(|contents| contents.owners(folder, trees.hash)) {
                Some(owners) => owners,
                None => ask_all(manager, folder, trees.find)?,
            }
        };
        let owners = Arc::new(owners);
        let mut known = KNOWN.write().unwrap_or_else(PoisonError::into_inner);
        // Never replaces one: another thread may be going through its `range`.
        Arc::clone(known.folders.entry(folder.into()).or_insert(owners))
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
    let mut roots: Vec<(usize, Box<[u8]>)> = Vec::new();
    // SAFETY: locked (caller), so its paks stay.
    for index in unsafe { (*manager).indexes() } {
        // SAFETY: as above.
        if let Some(name) = unsafe { root(index) }
            && !name.is_empty()
        {
            match roots.iter_mut().find(|(_, root)| **root == *name) {
                Some((count, _)) => *count = count.saturating_add(1),
                None => roots.push((1, name.into())),
            }
        }
    }
    roots.sort_by_key(|&(count, _)| cmp::Reverse(count));
    roots.into_iter().map(|(_, root)| root).collect()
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
/// `folder` must be one of a pak in the locked list.
unsafe fn inside<'a>(folder: *const Folder) -> impl Iterator<Item = &'a Folder> {
    // SAFETY: the game's own data (caller).
    let all = unsafe {
        let Folder { inside, count, .. } = &*folder;
        if inside.is_null() {
            &[]
        } else {
            slice::from_raw_parts(*inside, *count as usize)
        }
    };
    // SAFETY: as above.
    all.iter().filter_map(|&folder| unsafe { folder.as_ref() })
}

/// Goes through the first folders of all paks once, so that no pak must be asked for each of thousands of mods.
///
/// # Safety
/// The list of `manager` must be locked.
unsafe fn contents(manager: *const Manager, root: &[u8], hash: Hash) -> Contents {
    let mut contents = Contents {
        root: root.into(),
        paks: Vec::new(),
        unclear: Vec::new(),
        folders: HashMap::new(),
    };
    // SAFETY: the list is locked (caller), so its paks stay. The game reads the same.
    unsafe {
        let generated = Path::new(GENERATED).map_or(0, |name| hash(&raw const name));
        for (at, (pak, index)) in (*manager).with_files().enumerate() {
            contents.paks.push((pak as usize, index as usize));
            if (*index).other != 0 {
                contents.unclear.push(at);
                continue;
            }
            match self::root(index) {
                Some(name) if *name == *root => {}
                Some(_) => {
                    contents.unclear.push(at);
                    continue;
                }
                None => continue,
            }
            let mut add = |names| contents.folders.entry(names).or_default().push(at);
            for first in inside((*(*index).tree).root.cast()) {
                for second in inside(first) {
                    if first.name == generated {
                        inside(second).for_each(|third| add([first.name, second.name, third.name]));
                    } else {
                        add([first.name, second.name, 0]);
                    }
                }
            }
        }
    }
    contents
}

impl Contents {
    /// The same as [`ask_all`] and all of `unclear`, or `None` if the folder is not in `root` or written in an unusual
    /// way.
    ///
    /// # Safety
    /// The list that this is about must still be locked.
    unsafe fn owners(&self, folder: &[u8], hash: Hash) -> Option<Owners> {
        let folder = folder.strip_prefix(&*self.root)?.strip_prefix(b"/")?;
        let expected = if folder.starts_with(b"Generated/") { 3 } else { 2 };
        let mut names = [0; 3];
        let mut count = 0_usize;
        for part in folder.split(|&c| c == b'/') {
            if part.is_empty() {
                return None;
            }
            let part = Path::new(part)?;
            // SAFETY: the game's function for names.
            *names.get_mut(count)? = unsafe { hash(&raw const part) };
            count = count.checked_add(1)?;
        }
        if count != expected {
            return None;
        }
        let mut found = self.folders.get(&names).cloned().unwrap_or_default();
        found.extend(&self.unclear);
        found.sort_unstable();
        found.dedup();
        let paks = found.iter().filter_map(|&at| self.paks.get(at));
        Some(Owners::new(
            paks.map(|&(pak, index)| (pak as *const Pak, index)).collect(),
        ))
    }
}

impl Owners {
    fn new(found: Vec<(*const Pak, usize)>) -> Self {
        let (paks, ordered): (Vec<_>, Vec<_>) = found.into_iter().unzip();
        let mut sorted = ordered.clone();
        sorted.sort_unstable();
        let ops::Range { start, end } = paks.as_ptr_range();
        Self {
            ordered,
            sorted,
            range: [start, end],
            paks,
        }
    }
}

/// # Safety
/// As [`owners`].
unsafe fn ask_all(manager: *const Manager, folder: &[u8], node: FindNode) -> Option<Owners> {
    let path = Path::new(folder)?;
    let mut found = Vec::new();
    // SAFETY: the list is locked (caller), so its paks stay.
    unsafe {
        for (pak, index) in (*manager).with_files() {
            let may_have = if (*index).other != 0 {
                true
            } else if let Some(root) = root(index) {
                // The game takes the name of the root off the path. It would not do that for a shorter folder.
                root.len() > folder.len() || !node((*index).tree, &raw const path).is_null()
            } else {
                false
            };
            if may_have {
                found.push((pak, index as usize));
            }
        }
    }
    Some(Owners::new(found))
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

fn trees() -> Trees {
    let (folders, lookup) = addrs();
    // SAFETY: functions of the supported build.
    unsafe {
        Trees {
            find: function!(address(lookup.find_node) => FindNode),
            hash: function!(address(folders.hash) => Hash),
        }
    }
}

/// Whether a pak has nothing at this path for sure. `false` also means that nobody knows.
///
/// # Safety
/// `index` must be of a pak in the game's list, which must be locked.
pub(crate) unsafe fn lacks(index: *const Index, path: *const Path) -> bool {
    // SAFETY: valid pointers (caller).
    ON.load(Ordering::Relaxed) && unsafe { lacks_text(index, (*path).bytes()) }
}

/// # Safety
/// As [`lacks`].
unsafe fn lacks_text(index: *const Index, path: &[u8]) -> bool {
    if index.is_null() {
        return false;
    }
    // SAFETY: the list is locked (caller).
    let Some(owners) = (unsafe { owners(manager(), path, lookup::changes(), trees()) }) else {
        return false;
    };
    owners.sorted.binary_search(&(index as usize)).is_err()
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
        function!(address(folders.lock) => Lock)(lock);
        let answer = match owners(manager, path, lookup::changes(), trees()) {
            Some(owners) => owners.ordered.iter().find_map(|&index| ask(index as *const Index)),
            None => (*manager).indexes().find_map(&ask),
        };
        let unlock = ptr::read(address(folders.unlock) as *const usize);
        function!(unlock => Lock)(lock);
        answer.unwrap_or(false)
    }
}

/// Whether a file is in any pak, and not deleted by the first that knows it.
unsafe extern "system" fn has_file(path: *const Text) -> u8 {
    // SAFETY: the game's own arguments and functions.
    unsafe {
        let text = (*path).bytes();
        let find = function!(address(addrs().1.find_file) => FindFile);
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
        let has = function!(address(addrs().0.has_folder) => HasFolder);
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
            function!(address(original) => List)(index, path, a, b, c);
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
        if lacks_text((*pak).index, (*path).bytes()) {
            return 0;
        }
        function!(address(addrs().0.in_pak.1) => HasFile)(pak, path)
    }
}

/// The paks to go through for a path, or null for all.
///
/// # Safety
/// The game must have locked its list, and may use the result only until it unlocks it.
unsafe extern "system" fn paks_for(path: *const Text) -> *const [*const *const Pak; 2] {
    // SAFETY: the game's own path and list (caller).
    unsafe {
        let (path, manager) = ((*path).bytes(), manager());
        let Some(owners) = owners(manager, path, lookup::changes(), trees()) else {
            return ptr::null();
        };
        // `KNOWN` keeps it until the list changes, for which the game must unlock it first.
        &raw const owners.range
    }
}

/// How one of the game's loops through the list starts: `mov rbx, [list+10h]; mov eax, [list+1ch]; lea list, [rbx+rax*8]`,
/// the first pak and the end. `list` is `rdi` or `rsi`.
struct Loop {
    start: [u8; 11],
    /// `mov rdi, [rax+8]`, or `rsi`.
    end: [u8; 4],
}

const LOOP_RDI: Loop = Loop {
    start: [0x48, 0x8b, 0x5f, 0x10, 0x8b, 0x47, 0x1c, 0x48, 0x8d, 0x3c, 0xc3],
    end: [0x48, 0x8b, 0x78, 8],
};
const LOOP_RSI: Loop = Loop {
    start: [0x48, 0x8b, 0x5e, 0x10, 0x8b, 0x46, 0x1c, 0x48, 0x8d, 0x34, 0xc3],
    end: [0x48, 0x8b, 0x70, 8],
};
/// `mov rcx, r12`: where the loop has the path. Likewise `r14`, `r15`, `lea rcx, [rbp-20h]`.
const R12: &[u8] = &[0x4c, 0x89, 0xe1];
const R14: &[u8] = &[0x4c, 0x89, 0xf1];
const R15: &[u8] = &[0x4c, 0x89, 0xf9];
const LOCAL: &[u8] = &[0x48, 0x8d, 0x4d, 0xe0];
/// In the order of `Build::pak_loops`.
const LOOPS: [(Loop, &[u8]); 9] = [
    (LOOP_RDI, R12),
    (LOOP_RDI, R15),
    (LOOP_RDI, R14),
    (LOOP_RDI, R14),
    (LOOP_RDI, R14),
    (LOOP_RDI, R14),
    (LOOP_RDI, LOCAL),
    (LOOP_RSI, R15),
    (LOOP_RSI, R14),
];

/// The new start: asks `function` for the paks, and does what the game does if it returns null.
fn loop_start(at: &Loop, path: &[u8], function: usize) -> Vec<u8> {
    let mut code = path.to_vec();
    patch::call(&mut code, function);
    code.extend([
        0x48, 0x85, 0xc0, // test rax, rax
        0x74, 9, // je all
        0x48, 0x8b, 0x18, // mov rbx, [rax]
    ]);
    code.extend(at.end);
    code.extend([0xeb, 11]); // jmp end; all:
    code.extend(at.start);
    code
}

/// Gives the game's loops only the paks that may have a path. Needs [`install`].
///
/// # Safety
/// As [`install`].
pub(crate) unsafe fn install_loops(game: &Game) -> Result<(), patch::Error> {
    let Game { base, build, .. } = *game;
    let places: Vec<Splice<'_>> = LOOPS
        .iter()
        .zip(build.pak_loops)
        .map(|((at, path), place)| Splice {
            at: base.wrapping_add(place),
            expected: &at.start,
            code: loop_start(at, path, paks_for as *const () as usize),
        })
        .collect();
    // SAFETY: the game has just called the function that locks the list, so the stack is ready for another call and
    // only registers are in use that a call keeps. The new code sets the same registers (caller for the rest).
    unsafe { patch::splice(&places) }
}

/// Needs `lookup`, which counts changes of the list.
///
/// # Safety
/// `game` must be verified.
pub(crate) unsafe fn install(game: &Game) -> Result<(), patch::Error> {
    let Game { base, build, .. } = *game;
    CONTENTS.store(game.config.pak_contents, Ordering::Relaxed);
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
    ON.store(true, Ordering::Relaxed);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::mem;
    use std::{cell::Cell, sync::Mutex};
    use windows_sys::Win32::System::Memory::{MEM_COMMIT, MEM_RESERVE, PAGE_EXECUTE_READWRITE, VirtualAlloc};

    const ROOT: &str = "C:/Game/Data";

    #[repr(C)]
    struct TestTree {
        tree: Tree,
        files: Vec<&'static str>,
    }

    thread_local! {
        static ASKED: Cell<usize> = const { Cell::new(0) };
        /// The paks that the game's functions were called for.
        static PAKS: RefCell<Vec<*const Index>> = const { RefCell::new(Vec::new()) };
        static LOCKED: Cell<bool> = const { Cell::new(false) };
    }

    /// For tests that use `KNOWN`: tests run at the same time.
    static ONE_LIST: Mutex<()> = Mutex::new(());

    fn text(value: &str) -> Text {
        Text {
            place: [value.as_ptr(), ptr::null()],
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

    unsafe extern "system" fn hash(name: *const Path) -> u64 {
        // SAFETY: made by the test.
        let name = unsafe { (*name).bytes() };
        name.iter().fold(0xcbf2_9ce4_8422_2325, |hash, &c| {
            (hash ^ u64::from(c)).wrapping_mul(0x100_0000_01b3)
        })
    }

    const TREES: Trees = Trees { find, hash };

    /// The folders and files at `path` as the game keeps them, for as long as the test runs.
    fn make(name: &str, files: &[&str]) -> Folder {
        let mut inside: Vec<*const Folder> = Vec::new();
        let mut names: Vec<&str> = files.iter().filter_map(|file| file.split('/').next()).collect();
        names.sort_unstable();
        names.dedup();
        for name in names {
            let start = format!("{name}/");
            let files: Vec<&str> = files.iter().filter_map(|file| file.strip_prefix(&start)).collect();
            inside.push(Box::leak(Box::new(make(name, &files))));
        }
        let count = inside.len().try_into().unwrap();
        let name = Path::new(name.as_bytes()).unwrap();
        // SAFETY: a valid name.
        let name = unsafe { hash(&raw const name) };
        Folder {
            name,
            inside: inside.leak().as_ptr(),
            capacity: count,
            count,
        }
    }

    fn with_paks(contents: &[(&[&'static str], u8)], test: impl FnOnce(&Manager)) {
        let roots: Vec<Root> = contents
            .iter()
            .map(|(files, _)| Root {
                folder: make("", files),
                unused: [0; 0x10],
                name: text(ROOT),
            })
            .collect();
        let trees: Vec<TestTree> = contents
            .iter()
            .zip(&roots)
            .map(|((files, _), root)| TestTree {
                tree: Tree { root },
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
        assert_eq!(mem::offset_of!(Folder, inside), 8);
        assert_eq!(mem::offset_of!(Folder, count), 0x14);
        assert_eq!(mem::offset_of!(Text, length), 0x10);
        assert_eq!(mem::offset_of!(Text, capacity), 0x14);
    }

    #[test]
    #[cfg_attr(miri, ignore = "runs machine code")]
    fn loops_start_with_the_given_paks() {
        static LIST: [usize; 2] = [0x1111, 0x2222];
        unsafe extern "system" fn given(path: *const Text) -> *const [usize; 2] {
            if path.is_null() { ptr::null() } else { &raw const LIST }
        }
        for (at, enter, leave) in [
            // `push rbx; push rdi; sub rsp, 28h; mov r14, rcx; mov rdi, rdx`, and back: `lea rax, [rbx+rdi]`
            (LOOP_RDI, [0x57, 0xfa], [0x3b, 0x5f]),
            (LOOP_RSI, [0x56, 0xf2], [0x33, 0x5e]),
        ] {
            let mut code = vec![
                0x53, enter[0], 0x41, 0x56, 0x48, 0x83, 0xec, 0x20, 0x49, 0x89, 0xce, 0x48, 0x8b, enter[1],
            ];
            code.extend(loop_start(&at, R14, given as *const () as usize));
            code.extend([
                0x48, 0x8d, 0x04, leave[0], 0x48, 0x83, 0xc4, 0x20, 0x41, 0x5e, leave[1], 0x5b, 0xc3,
            ]);
            let manager = Manager {
                unused: [0; 2],
                paks: 0x4000 as *const *const Pak,
                capacity: 9,
                count: 3,
                unused2: [0; 0x70],
                lock: [0],
            };
            // SAFETY: our own code in our own page.
            unsafe {
                let page = VirtualAlloc(ptr::null(), 0x1000, MEM_COMMIT | MEM_RESERVE, PAGE_EXECUTE_READWRITE);
                ptr::copy_nonoverlapping(code.as_ptr(), page.cast(), code.len());
                let sum =
                    function!(page as usize => unsafe extern "system" fn(*const Manager, *const Manager) -> usize);
                assert_eq!(sum(&raw const manager, &raw const manager), 0x3333);
                assert_eq!(sum(ptr::null(), &raw const manager), 0x4000 + 0x4000 + 3 * 8);
            }
        }
    }

    unsafe extern "system" fn game_lock(_: *mut c_void) {
        assert!(!LOCKED.replace(true));
    }

    unsafe extern "system" fn game_unlock(_: *mut c_void) {
        assert!(LOCKED.replace(false));
    }

    unsafe extern "system" fn game_find_file(index: *const Index, path: *const Path, _: u8, _: u8) -> *const u64 {
        static ENTRIES: [u64; 2] = [7, DELETED];
        assert!(LOCKED.get());
        PAKS.with_borrow_mut(|paks| paks.push(index));
        // SAFETY: made by the test. `find` returns the name of a file.
        unsafe {
            if (*index).other != 0 {
                return ptr::null();
            }
            let file = find((*index).tree, path).cast::<&str>();
            file.as_ref().map_or(ptr::null(), |file| {
                &raw const ENTRIES[usize::from(file.ends_with("deleted"))]
            })
        }
    }

    unsafe extern "system" fn game_has_folder(index: *const Index, path: *const Text) -> u8 {
        // SAFETY: made by the test.
        unsafe {
            let path = Path::new((*path).bytes()).unwrap();
            (!game_find_file(index, &raw const path, 0, 0).is_null()).into()
        }
    }

    unsafe extern "system" fn game_list(index: *const Index, _: *const Text, a: usize, b: usize, c: usize) {
        assert_eq!([a, b, c], [1, 2, 3]);
        PAKS.with_borrow_mut(|paks| paks.push(index));
    }

    unsafe extern "system" fn game_pak_has_file(pak: *const Pak, _: *const Path) -> u8 {
        // SAFETY: made by the test.
        PAKS.with_borrow_mut(|paks| paks.push(unsafe { (*pak).index }));
        1
    }

    #[test]
    #[cfg_attr(miri, ignore = "calls the stand-in game")]
    fn hooks_ask_only_the_paks_that_may_have_it() {
        let _one = ONE_LIST.lock();
        let (folders, lookup) = (&game::DX11.folders, &game::DX11.lookup);
        let base = crate::fake_game::map(
            game::DX11.image_size as usize,
            &[
                (lookup.find_node, find as FindNode as usize),
                (lookup.find_file, game_find_file as FindFile as usize),
                (folders.hash, hash as Hash as usize),
                (folders.lock, game_lock as Lock as usize),
                (folders.has_folder, game_has_folder as HasFolder as usize),
                (folders.lists[0].1, game_list as List as usize),
                (folders.lists[1].1, game_list as List as usize),
                (folders.in_pak.1, game_pak_has_file as HasFile as usize),
            ],
        );
        BASE.store(base, Ordering::Relaxed);
        let contents: [(&[&'static str], u8); 3] = [
            (&["Public/A/x", "Public/A/deleted"], 0),
            (&["Public/B/x"], 0),
            (&["Public/Z/x"], 1),
        ];
        with_paks(&contents, |manager| {
            // SAFETY: free space in the stand-in image, and hooks called with the game's layouts.
            unsafe {
                ((base + folders.unlock) as *mut usize).write_unaligned(game_unlock as Lock as usize);
                ((base + folders.manager) as *mut *const Manager).write_unaligned(manager);
                let paks: Vec<_> = manager.with_files().collect();
                let [(pak_a, a), (pak_b, b), (_, unclear)] = paks[..] else {
                    panic!()
                };
                // The paks that `hook` asked, and its answer
                let ask = |path: &str, hook: &dyn Fn(*const Text) -> u8| {
                    let path = format!("{ROOT}/{path}");
                    let answer = hook(ptr::from_ref(&text(&path)));
                    assert!(!LOCKED.get());
                    (answer, PAKS.take())
                };
                let file = |path: &str| ask(path, &|path| has_file(path));
                assert_eq!(file("Public/A/x"), (1, vec![a]));
                assert_eq!(file("Public/A/deleted"), (0, vec![a]));
                assert_eq!(file("Public/B/x"), (1, vec![b]));
                assert_eq!(file("Public/B/missing"), (0, vec![b, unclear]));
                assert_eq!(file("Public/None/x"), (0, vec![unclear]));
                assert_eq!(
                    file("top.txt"),
                    (0, vec![a, b, unclear]),
                    "no folder of a mod: all, as the game does"
                );
                let folder = |path: &str| ask(path, &|path| has_folder(path));
                assert_eq!(folder("Public/B"), (1, vec![b]));
                assert_eq!(folder("Public/None"), (0, vec![unclear]));
                for hook in [list_files as List, list_some_files] {
                    let list = |index| {
                        let hook = move |path| {
                            hook(index, path, 1, 2, 3);
                            0
                        };
                        ask("Public/B", &hook).1
                    };
                    assert_eq!([list(a), list(b), list(unclear)], [vec![], vec![b], vec![unclear]]);
                }
                let in_pak = |pak| {
                    ask("Public/B/x", &|path| {
                        let path = Path::new((*path).bytes()).unwrap();
                        pak_has_file(pak, &raw const path)
                    })
                };
                assert_eq!(in_pak(pak_a), (0, vec![]));
                assert_eq!(in_pak(pak_b), (1, vec![b]));
                let range = |path: &str| {
                    let path = format!("{ROOT}/{path}");
                    let [start, end] = *paks_for(ptr::from_ref(&text(&path))).as_ref()?;
                    Some(slice::from_raw_parts(start, end.offset_from_unsigned(start)).to_vec())
                };
                assert_eq!(range("Public/B/x"), Some(vec![pak_b, paks[2].0]));
                assert_eq!(range("top.txt"), None);
            }
        });
    }

    #[test]
    fn answers_like_all_paks_and_asks_fewer() {
        let _one = ONE_LIST.lock();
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
            // Not the number that `lookup` starts with, which the hooks use.
            for changes in 1000..1002 {
                for path in paths {
                    let whole = format!("{ROOT}/{path}");
                    let path = Path::new(whole.as_bytes()).unwrap();
                    // SAFETY: test data for the test's function.
                    unsafe {
                        let owners = owners(manager, whole.as_bytes(), changes, TREES).unwrap();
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
                    assert!(unsafe { owners(manager, whole.as_bytes(), changes, TREES) }.is_some());
                }
                assert_eq!(ASKED.get(), 0);
            }
        });
        // Other paks, at other or the same addresses: only the number of changes tells.
        with_paks(&[(&["Public/New/x"], 0), (&["Public/A/x"], 0)], |manager| {
            // SAFETY: as above.
            let owners =
                |path: &str| unsafe { owners(manager, format!("{ROOT}/{path}").as_bytes(), 1002, TREES) }.unwrap();
            assert_eq!(owners("Public/New/x").ordered.len(), 1);
            assert_eq!(owners("Public/A/x").ordered.len(), 1);
            assert_eq!(owners("Public/B/x").ordered.len(), 0);
        });
    }

    /// As with a save, which is in the list while it is loaded.
    #[test]
    fn always_asks_paks_that_start_elsewhere() {
        with_paks(&[(&["Public/A/x"], 0), (&["Public/B/x"], 1), (&[], 0)], |manager| {
            // SAFETY: test data for the test's functions.
            unsafe {
                let all = super::contents(manager, b"C:/Saves", hash);
                assert_eq!(all.owners(b"C:/Saves/Public/C", hash).unwrap().ordered.len(), 3);
                assert!(all.owners(format!("{ROOT}/Public/A").as_bytes(), hash).is_none());
            }
        });
    }

    #[test]
    fn goes_through_all_paks_once() {
        let contents: [(&[&'static str], u8); 6] = [
            (
                &[
                    "Public/A/x",
                    "Public/A/f/y",
                    "Generated/Public/A/t",
                    "Generated/Public/B/t",
                ],
                0,
            ),
            (&["Mods/A/meta.lsx", "Public/B/x", "Localization/English/a.xml"], 0),
            (&["Public/Z/x"], 1),
            (&[], 0),
            (&["top.txt", "Public/A/x", "Generated/Mods/A/t"], 0),
            (&["Public/file.txt"], 0),
        ];
        let folders = [
            "Public/A",
            "Public/B",
            "Public/Z",
            "Mods/A",
            "Mods/B",
            "Generated/Public/A",
            "Generated/Public/B",
            "Generated/Mods/A",
            "Generated/Mods/B",
            "Localization/English",
            "Public/file.txt",
            "None/None",
            "public/A",
        ];
        with_paks(&contents, |manager| {
            // SAFETY: test data for the test's functions.
            let all = unsafe { super::contents(manager, ROOT.as_bytes(), hash) };
            for folder in folders {
                let folder = format!("{ROOT}/{folder}");
                ASKED.set(0);
                // SAFETY: as above.
                unsafe {
                    let actual = all.owners(folder.as_bytes(), hash).unwrap();
                    assert_eq!(ASKED.get(), 0);
                    let expected = ask_all(manager, folder.as_bytes(), find).unwrap();
                    assert_eq!(actual.ordered, expected.ordered, "{folder}");
                    assert_eq!(actual.sorted, expected.sorted);
                    assert_eq!(actual.paks, expected.paks);
                }
            }
            for unusual in [
                "/Public/A/",
                "/Public//A",
                "/Generated/Public/",
                "2/Public/A",
                "/Public",
            ] {
                let folder = format!("{ROOT}{unusual}");
                // SAFETY: as above.
                assert!(unsafe { all.owners(folder.as_bytes(), hash) }.is_none(), "{folder}");
            }
        });
    }
}
