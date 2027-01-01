//! Replaces the hooks and patches of a debug build while the game runs. `reload.ps1` is the front end.
//!
//! This file is the same in every mod. Change it in the template, then copy it.
//! A reload loads a fresh copy of the DLL, undoes the old edits while all other threads are paused, and runs
//! `crate::install` in the new copy. If that fails, the old edits come back. Old copies stay loaded, because a thread
//! can still be inside them. Player builds contain only the small stand-ins below.

#[cfg(feature = "debug-tools")]
#[allow(unused_imports, reason = "only mods with their own threads need `retired`")]
pub(crate) use live::{edit, enter, overlay, retired, start};

/// For the test on the real executable: runs `install`, undoes every edit, and compares the whole image.
#[cfg(all(test, feature = "debug-tools"))]
pub(crate) use live::assert_reversible;

/// Opens the log and installs the mod. `dll` is the path of this DLL.
#[cfg(not(feature = "debug-tools"))]
pub(crate) fn start(dll: &std::path::Path) {
    if let Some(folder) = dll.parent() {
        first_install(folder);
    }
}

/// Call this before a hook group installs. False means: leave the group alone, the running copy keeps it.
///
/// `restart_only` is the reason why the group cannot be replaced in a running game.
#[cfg(not(feature = "debug-tools"))]
pub(crate) const fn enter(_restart_only: Option<&'static str>) -> bool {
    true
}

/// Every write to game code or static game data goes through here. `ranges` are the `(address, length)` pairs that
/// `write` may change. `None` means that nothing was written.
///
/// During a reload the other threads are paused, so `write` must not allocate, log or take a lock.
///
/// # Safety
/// The ranges must stay readable.
#[cfg(not(feature = "debug-tools"))]
#[expect(clippy::unnecessary_wraps, reason = "same signature as the debug build")]
pub(crate) unsafe fn edit<R>(_ranges: &[(usize, usize)], write: impl FnOnce() -> R) -> Option<R> {
    Some(write())
}

/// Puts the original bytes of edits that survive a reload into `bytes`, a copy of the memory at `address`.
#[cfg(not(feature = "debug-tools"))]
pub(crate) const fn overlay(_address: usize, _bytes: &mut [u8]) {}

/// True once a newer copy took over. The threads of each group that a reload can replace must then return.
/// Threads of a `restart_only` group go on, because the group stays active.
#[cfg(not(feature = "debug-tools"))]
#[allow(dead_code, reason = "only mods with their own threads need it")]
pub(crate) const fn retired() -> bool {
    false
}

fn first_install(folder: &std::path::Path) {
    crate::log::open(&folder.join(concat!(env!("CARGO_CRATE_NAME"), ".log")), false);
    match crate::install(folder) {
        Ok(summary) => crate::log::line(format_args!("{} active: {summary}", env!("CARGO_PKG_VERSION"))),
        Err(reason) => crate::log::line(format_args!("not active: {reason}")),
    }
}

#[cfg(feature = "debug-tools")]
mod live {
    use core::{ffi::c_void, mem, ops::Range, ptr, slice};
    use std::{
        ffi::OsString,
        fs,
        os::windows::ffi::{OsStrExt, OsStringExt},
        path::{Path, PathBuf},
        sync::{
            Mutex, MutexGuard, PoisonError,
            atomic::{AtomicBool, Ordering::SeqCst},
        },
        thread,
        time::{Duration, SystemTime},
    };

    use windows_sys::Win32::{
        Foundation::{CloseHandle, HANDLE, HWND},
        System::{
            Diagnostics::Debug::{CONTEXT, CONTEXT_CONTROL_AMD64, FlushInstructionCache, GetThreadContext},
            LibraryLoader::{GetProcAddress, LoadLibraryW},
            Memory::{
                MEM_COMMIT, MEMORY_BASIC_INFORMATION, PAGE_EXECUTE_READWRITE, PAGE_READWRITE, VirtualProtect,
                VirtualQuery,
            },
            Threading::{
                CreateMutexW, GetCurrentProcess, GetCurrentThreadId, GetThreadId, INFINITE, ReleaseMutex, ResumeThread,
                SuspendThread, WaitForSingleObject,
            },
        },
        UI::WindowsAndMessaging::{KillTimer, SetTimer},
    };

    use crate::log;

    const HOT_FOLDER: &str = concat!(env!("CARGO_CRATE_NAME"), "-hot");
    const REASON: &str = "reason.txt";
    const VERSION: u32 = 1;

    static JOURNAL: Mutex<Journal> = Mutex::new(Journal {
        edits: Vec::new(),
        keep: false,
        skipped: Vec::new(),
        problem: None,
    });
    /// This copy installs into a running game.
    static RELOADING: AtomicBool = AtomicBool::new(false);
    /// The edits of this copy are undone, so its code must not write any more.
    static UNDONE: AtomicBool = AtomicBool::new(false);
    static RETIRED: AtomicBool = AtomicBool::new(false);
    /// The mod folder and this DLL, until the watcher starts.
    static WAITING: Mutex<Option<(PathBuf, PathBuf)>> = Mutex::new(None);

    struct Edit {
        at: usize,
        old: Vec<u8>,
        new: Vec<u8>,
        /// The edit survives reloads.
        keep: bool,
    }

    struct Journal {
        edits: Vec<Edit>,
        /// `keep` for the edits of the group that installs now.
        keep: bool,
        /// Reasons of the groups that this copy left to the running one.
        skipped: Vec<&'static str>,
        problem: Option<String>,
    }

    impl Journal {
        fn add(&mut self, at: usize, old: &[u8], new: &[u8]) {
            if let Some(index) = self.edits.iter().position(|e| e.at == at && e.old.len() == old.len()) {
                if let Some(edit) = self.edits.get_mut(index) {
                    edit.new = new.to_vec();
                    // A kept group may change this place again, so later copies must know it.
                    if edit.old == edit.new && !edit.keep {
                        self.edits.remove(index);
                    }
                }
            } else if old != new || self.keep {
                let end = at.saturating_add(old.len());
                if self
                    .edits
                    .iter()
                    .any(|e| at < e.at.saturating_add(e.old.len()) && e.at < end)
                {
                    self.problem = Some(format!("two edits overlap at {at:#x}"));
                }
                self.edits.push(Edit {
                    at,
                    old: old.to_vec(),
                    new: new.to_vec(),
                    keep: self.keep,
                });
            }
        }
    }

    fn journal() -> MutexGuard<'static, Journal> {
        JOURNAL.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(crate) fn enter(restart_only: Option<&'static str>) -> bool {
        let mut journal = journal();
        journal.keep = restart_only.is_some();
        match restart_only {
            Some(reason) if RELOADING.load(SeqCst) => {
                if !journal.skipped.contains(&reason) {
                    journal.skipped.push(reason);
                }
                false
            }
            _ => true,
        }
    }

    pub(crate) unsafe fn edit<R>(ranges: &[(usize, usize)], write: impl FnOnce() -> R) -> Option<R> {
        let mut journal = journal();
        // After a reload, only the groups that stay active may still write.
        let kept =
            |&(at, len): &(usize, usize)| journal.edits.iter().any(|e| e.keep && e.at == at && e.old.len() == len);
        if UNDONE.load(SeqCst) && !ranges.iter().all(kept) {
            return None;
        }
        // SAFETY: the ranges stay readable (caller).
        let read = |&(at, len): &(usize, usize)| unsafe { slice::from_raw_parts(at as *const u8, len) }.to_vec();
        let before: Vec<_> = ranges.iter().map(read).collect();
        let result = if RELOADING.load(SeqCst) {
            paused(ranges, write)?
        } else {
            write()
        };
        for (range, old) in ranges.iter().zip(&before) {
            journal.add(range.0, old, &read(range));
        }
        Some(result)
    }

    pub(crate) fn overlay(address: usize, bytes: &mut [u8]) {
        for edit in &journal().edits {
            for (at, &old) in (edit.at..).zip(&edit.old) {
                if let Some(byte) = at.checked_sub(address).and_then(|index| bytes.get_mut(index)) {
                    *byte = old;
                }
            }
        }
    }

    #[allow(dead_code, reason = "only mods with their own threads need it")]
    pub(crate) fn retired() -> bool {
        RETIRED.load(SeqCst)
    }

    pub(crate) fn start(dll: &Path) {
        let Some(folder) = dll.parent() else { return };
        if folder.ends_with(HOT_FOLDER) {
            return; // The running copy calls `hot_start`.
        }
        super::first_install(folder);
        let hot = folder.join(HOT_FOLDER);
        for file in fs::read_dir(&hot).into_iter().flatten().flatten() {
            if file.path().extension().is_some_and(|extension| extension == "dll") {
                let _ = fs::remove_file(file.path());
            }
        }
        let _ = fs::create_dir_all(&hot);
        watch_later(folder.to_owned(), dll.to_owned());
    }

    /// Starts the watcher when the game handles window messages on this thread. A thread that starts during `Init`
    /// would run game code that the game has not set up yet.
    fn watch_later(folder: PathBuf, dll: PathBuf) {
        *WAITING.lock().unwrap_or_else(PoisonError::into_inner) = Some((folder, dll));
        // SAFETY: a timer without a window belongs to this thread, and `on_timer` has the right signature.
        if unsafe { SetTimer(ptr::null_mut(), 0, 0, Some(on_timer)) } == 0 {
            log::line(format_args!("debug-tools: no timer, so this session cannot reload"));
        }
    }

    unsafe extern "system" fn on_timer(_: HWND, _: u32, timer: usize, _: u32) {
        // SAFETY: the timer of this thread that called.
        unsafe { KillTimer(ptr::null_mut(), timer) };
        let waiting = WAITING.lock().unwrap_or_else(PoisonError::into_inner).take();
        if let Some((folder, dll)) = waiting {
            log::line(format_args!(
                "debug-tools enabled: reloads from {}",
                folder.join(HOT_FOLDER).display()
            ));
            watch(folder, dll, 0);
        }
    }

    fn watch(folder: PathBuf, dll: PathBuf, generation: u32) {
        thread::spawn(move || {
            let hot = folder.join(HOT_FOLDER);
            let next = hot.join("next.dll");
            let configs = ["ini", "toml"].map(|kind| folder.join(env!("CARGO_CRATE_NAME")).with_extension(kind));
            let stamp = |path: &PathBuf| -> Option<SystemTime> { fs::metadata(path).ok()?.modified().ok() };
            let stamps = || (stamp(&next), configs.each_ref().map(stamp));
            let mut seen = stamps();
            let mut generation = generation;
            loop {
                thread::sleep(Duration::from_millis(200));
                let now = stamps();
                if now == seen {
                    continue;
                }
                let source = if now.0 != seen.0 && now.0.is_some() {
                    &next
                } else {
                    &dll
                };
                seen = now;
                generation = generation.wrapping_add(1);
                let copy = hot.join(format!("{}-{generation}.dll", std::process::id()));
                match reload(source, &copy, generation) {
                    Ok(()) => return,
                    Err(reason) => report(&hot, &format!("{generation} failed: {reason}")),
                }
            }
        });
    }

    fn report(hot: &Path, text: &str) {
        log::line(format_args!("reload {text}"));
        let _ = fs::write(hot.join("status.txt"), text);
    }

    #[repr(C)]
    struct RawEdit {
        at: usize,
        len: usize,
        old: *const u8,
        new: *const u8,
    }

    /// What the running copy tells the next one. All pointers stay valid, because no copy is ever unloaded.
    #[repr(C)]
    struct Handoff {
        version: u32,
        generation: u32,
        dll: *const u16,
        dll_len: usize,
        edits: *const RawEdit,
        edit_count: usize,
    }

    const INSTALLED: u32 = 0;
    const REFUSED: u32 = 1;
    type HotStart = unsafe extern "system" fn(*const Handoff) -> u32;

    fn reload(source: &Path, copy: &Path, generation: u32) -> Result<(), String> {
        fs::copy(source, copy).map_err(|error| format!("cannot copy {}: {error}", source.display()))?;
        let mut path: Vec<u16> = copy.as_os_str().encode_wide().collect();
        let dll_len = path.len();
        path.push(0);
        // SAFETY: a null-terminated path. The DLL does nothing on load, because it is in the reload folder.
        let module = unsafe { LoadLibraryW(path.as_ptr()) };
        if module.is_null() {
            return Err(format!("cannot load the new DLL: {}", std::io::Error::last_os_error()));
        }
        // SAFETY: a loaded module and a null-terminated name.
        let hot_start = unsafe { GetProcAddress(module, c"hot_start".as_ptr().cast()) }
            .ok_or("the new DLL is not a debug build of this mod")?;
        #[expect(clippy::disallowed_methods, reason = "the handoff version guards this signature")]
        // SAFETY: every debug build exports `hot_start` with this signature.
        let hot_start = unsafe { mem::transmute::<unsafe extern "system" fn() -> isize, HotStart>(hot_start) };

        let mut old = journal();
        if let Some(problem) = &old.problem {
            return Err(format!("{problem}; restart the game"));
        }
        let (kept, replaced): (Vec<Edit>, Vec<Edit>) = mem::take(&mut old.edits).into_iter().partition(|e| e.keep);
        let undone = swap(&replaced, false);
        if undone.is_ok() {
            UNDONE.store(true, SeqCst);
        }
        drop(old);
        let result = undone.and_then(|()| {
            let edits: Vec<RawEdit> = kept
                .iter()
                .map(|edit| RawEdit {
                    at: edit.at,
                    len: edit.old.len(),
                    old: edit.old.as_ptr(),
                    new: edit.new.as_ptr(),
                })
                .collect();
            let handoff = Handoff {
                version: VERSION,
                generation,
                dll: path.as_ptr(),
                dll_len,
                edits: edits.as_ptr(),
                edit_count: edits.len(),
            };
            // SAFETY: the handoff and everything it points to live until the call returns.
            match unsafe { hot_start(&raw const handoff) } {
                INSTALLED => Ok(()),
                REFUSED => {
                    swap(&replaced, true)
                        .map_err(|error| format!("cannot restore the old hooks: {error}; restart the game"))?;
                    UNDONE.store(false, SeqCst);
                    let reason = copy.with_file_name(REASON);
                    let reason = fs::read_to_string(reason).unwrap_or_default();
                    Err(format!("{reason}. The old hooks are back"))
                }
                _ => Err("the new hooks failed halfway; restart the game".into()),
            }
        });
        let mut old = journal();
        old.edits.extend(kept);
        if result.is_ok() {
            RETIRED.store(true, SeqCst);
        } else {
            old.edits.extend(replaced);
        }
        result
    }

    /// Takes over from the running copy. Not for the game or a mod loader.
    ///
    /// # Safety
    /// `handoff` must come from `reload` of the same version.
    #[unsafe(no_mangle)]
    unsafe extern "system" fn hot_start(handoff: *const Handoff) -> u32 {
        // SAFETY: the version is the first field in every version (caller).
        if unsafe { handoff.cast::<u32>().read() } != VERSION {
            return REFUSED;
        }
        // SAFETY: the caller keeps the handoff and its arrays alive during this call.
        let (generation, dll) = unsafe {
            let handoff = &*handoff;
            for raw in slice::from_raw_parts(handoff.edits, handoff.edit_count) {
                journal().edits.push(Edit {
                    at: raw.at,
                    old: slice::from_raw_parts(raw.old, raw.len).to_vec(),
                    new: slice::from_raw_parts(raw.new, raw.len).to_vec(),
                    keep: true,
                });
            }
            let dll = OsString::from_wide(slice::from_raw_parts(handoff.dll, handoff.dll_len));
            (handoff.generation, PathBuf::from(dll))
        };
        let inherited = journal().edits.len();
        let Some((hot, folder)) = dll
            .parent()
            .and_then(|hot| Some((hot.to_owned(), hot.parent()?.to_owned())))
        else {
            return REFUSED;
        };
        log::open(&folder.join(concat!(env!("CARGO_CRATE_NAME"), ".log")), true);

        RELOADING.store(true, SeqCst);
        let mut result = crate::install(&folder);
        RELOADING.store(false, SeqCst);
        let mut journal = journal();
        if let Some(problem) = journal.problem.take() {
            result = Err(problem);
        }
        match result {
            Ok(summary) => {
                let mut text = format!("{generation} ok: {summary}");
                for reason in mem::take(&mut journal.skipped) {
                    text.push_str("\n  not replaced until a restart: ");
                    text.push_str(reason);
                }
                drop(journal);
                report(&hot, &text);
                watch(folder, dll, generation);
                INSTALLED
            }
            Err(reason) => {
                let own = inherited.min(journal.edits.len());
                let new = journal.edits.split_off(own);
                let undone = swap(&new, false);
                RETIRED.store(true, SeqCst);
                UNDONE.store(true, SeqCst);
                let _ = fs::write(hot.join(REASON), reason);
                if let Err(error) = undone {
                    log::line(format_args!("reload {generation}: cannot undo: {error}"));
                    return u32::MAX;
                }
                REFUSED
            }
        }
    }

    /// Writes the new or the old bytes of all edits at once.
    fn swap(edits: &[Edit], to_new: bool) -> Result<(), String> {
        let sides = |edit: &Edit| -> (*const u8, *const u8) {
            let (old, new) = (edit.old.as_ptr(), edit.new.as_ptr());
            if to_new { (old, new) } else { (new, old) }
        };
        for edit in edits {
            // SAFETY: `edit` recorded a readable range, and both sides have its length.
            let same = unsafe {
                slice::from_raw_parts(edit.at as *const u8, edit.old.len())
                    == slice::from_raw_parts(sides(edit).0, edit.old.len())
            };
            if !same {
                return Err(format!("something else changed the code at {:#x}", edit.at));
            }
        }
        let ranges: Vec<_> = edits.iter().map(|edit| (edit.at, edit.old.len())).collect();
        let mut access = vec![0_u32; edits.len()];
        // Nothing in here may allocate: a paused thread can hold the heap lock.
        let write = || {
            for (index, edit) in edits.iter().enumerate() {
                let Some(old) = access.get_mut(index) else { return false };
                if !protect(edit, PAGE_EXECUTE_READWRITE, old) {
                    for (edit, old) in edits.iter().zip(&mut access).take(index).rev() {
                        protect(edit, *old, &mut 0);
                    }
                    return false;
                }
            }
            for edit in edits {
                // SAFETY: the range is writable now, and no thread is inside it.
                unsafe {
                    ptr::copy_nonoverlapping(sides(edit).1, edit.at as *mut u8, edit.old.len());
                    FlushInstructionCache(GetCurrentProcess(), edit.at as *const c_void, edit.old.len());
                }
            }
            // In reverse, because edits on one page recorded each other's temporary access.
            for (edit, old) in edits.iter().zip(&mut access).rev() {
                protect(edit, *old, &mut 0);
            }
            true
        };
        match paused(&ranges, write) {
            Some(true) => Ok(()),
            Some(false) => Err("Windows refused to make the code writable".into()),
            None => Err("a thread stayed inside the code to change or a hooked call".into()),
        }
    }

    #[expect(clippy::disallowed_methods, reason = "undoes edits whose bytes were just checked")]
    fn protect(edit: &Edit, access: u32, old: &mut u32) -> bool {
        // SAFETY: a range inside the game that the mod already changed once.
        unsafe { VirtualProtect(edit.at as *const c_void, edit.old.len(), access, old) != 0 }
    }

    #[link(name = "ntdll", kind = "raw-dylib")]
    unsafe extern "system" {
        /// Unlike a snapshot, this allocates nothing, so it is safe while other threads are paused.
        fn NtGetNextThread(process: HANDLE, last: HANDLE, access: u32, flags: u32, more: u32, next: *mut HANDLE)
        -> i32;
    }

    const MAX_THREADS: usize = 4096;

    /// The right to pause threads. Two mods of one game that paused each other would freeze it for good.
    struct Turn(HANDLE);

    impl Turn {
        fn wait() -> Self {
            let name = format!("Local\\rust-native-mod-reload-{}\0", std::process::id());
            let name: Vec<u16> = name.encode_utf16().collect();
            // SAFETY: a null-terminated name, and the mutex that it names.
            unsafe {
                let turn = CreateMutexW(ptr::null(), 0, name.as_ptr());
                assert!(!turn.is_null(), "no mutex for reloads");
                WaitForSingleObject(turn, INFINITE);
                Self(turn)
            }
        }
    }

    impl Drop for Turn {
        fn drop(&mut self) {
            // SAFETY: `wait` got the mutex on this thread.
            unsafe {
                ReleaseMutex(self.0);
                CloseHandle(self.0);
            }
        }
    }

    /// All other threads of the process, suspended until this is dropped.
    struct Paused(
        Vec<(u32, HANDLE)>,
        #[expect(dead_code, reason = "held until the threads run again")] Turn,
    );

    impl Paused {
        fn all() -> Self {
            const SUSPEND_CONTEXT_QUERY: u32 = 0x0002 | 0x0008 | 0x0040;
            let mut threads = Self(Vec::with_capacity(MAX_THREADS), Turn::wait());
            // SAFETY: no arguments.
            let own = unsafe { GetCurrentThreadId() };
            // A running thread can start another one, so repeat until a pass finds nothing new.
            loop {
                let found = threads.0.len();
                let mut last: HANDLE = ptr::null_mut();
                let mut owned = false;
                loop {
                    let mut next: HANDLE = ptr::null_mut();
                    // SAFETY: `last` is null or an open thread handle.
                    let status = unsafe {
                        NtGetNextThread(GetCurrentProcess(), last, SUSPEND_CONTEXT_QUERY, 0, 0, &raw mut next)
                    };
                    if !last.is_null() && !owned {
                        // SAFETY: this loop opened the handle and did not keep it.
                        unsafe { CloseHandle(last) };
                    }
                    if status != 0 {
                        break;
                    }
                    // SAFETY: an open thread handle.
                    let id = unsafe { GetThreadId(next) };
                    owned = id != own
                        && threads.0.len() < MAX_THREADS
                        && !threads.0.iter().any(|&(known, _)| known == id)
                        // SAFETY: an open thread handle with this access. `drop` resumes the thread.
                        && unsafe { SuspendThread(next) } != u32::MAX;
                    if owned {
                        threads.0.push((id, next));
                    }
                    last = next;
                }
                if threads.0.len() == found {
                    return threads;
                }
            }
        }

        /// No thread executes inside a range or returns into one, or is in a function called at the end of one.
        /// A thread at the start of a range is fine. The ranges must stay readable.
        fn outside(&self, ranges: &[(usize, usize)]) -> bool {
            #[repr(C, align(16))]
            struct Aligned(CONTEXT);

            let inside = |address: usize| {
                ranges.iter().any(|&(at, len)| {
                    let end = at.saturating_add(len);
                    address > at && (address < end || address == end && ends_in_call(at, len))
                })
            };
            self.0.len() < MAX_THREADS
                && self.0.iter().all(|&(_, thread)| {
                    let mut context = Aligned(CONTEXT::default());
                    context.0.ContextFlags = CONTEXT_CONTROL_AMD64;
                    // SAFETY: a suspended thread and an aligned context. This also waits until the thread has stopped.
                    if unsafe { GetThreadContext(thread, &raw mut context.0) } == 0 {
                        return true; // The thread has ended.
                    }
                    let [next, top] =
                        [context.0.Rip, context.0.Rsp].map(|word| usize::from_le_bytes(word.to_le_bytes()));
                    if inside(next) {
                        return false;
                    }
                    let Some(used) = used_stack(top) else { return false };
                    // SAFETY: readable stack of a suspended thread.
                    !(used.start..used.end.saturating_sub(7))
                        .step_by(8)
                        .any(|at| inside(unsafe { (at as *const usize).read_volatile() }))
                })
        }
    }

    impl Drop for Paused {
        fn drop(&mut self) {
            for &(_, thread) in &self.0 {
                // SAFETY: `all` suspended this thread and owns the handle.
                unsafe {
                    ResumeThread(thread);
                    CloseHandle(thread);
                }
            }
        }
    }

    /// The readable part of a paused thread's stack. The top can be in the guard page below it, or in reserved memory
    /// under that, if the thread made room and did not use it yet. Reading there would fault and break the stack.
    fn used_stack(top: usize) -> Option<Range<usize>> {
        let mut start = top;
        for _ in 0..3 {
            let mut region = MEMORY_BASIC_INFORMATION::default();
            // SAFETY: a query into a local structure.
            if unsafe { VirtualQuery(start as *const c_void, &raw mut region, mem::size_of_val(&region)) } == 0 {
                return None;
            }
            let end = (region.BaseAddress as usize).saturating_add(region.RegionSize);
            if region.State == MEM_COMMIT && region.Protect == PAGE_READWRITE {
                return Some(start..end);
            }
            start = end;
        }
        None
    }

    /// Whether a readable range ends in a direct call or a call through a pointer.
    fn ends_in_call(at: usize, len: usize) -> bool {
        // SAFETY: the range is readable (caller).
        let code = unsafe { slice::from_raw_parts(at as *const u8, len) };
        matches!(code, [.., 0xE8, _, _, _, _] | [.., 0xFF, 0x15, _, _, _, _])
    }

    /// Runs `write` while every other thread is paused outside the ranges. `None` if a thread does not leave them.
    fn paused<R>(ranges: &[(usize, usize)], write: impl FnOnce() -> R) -> Option<R> {
        for _ in 0..200 {
            let threads = Paused::all();
            if threads.outside(ranges) {
                return Some(write());
            }
            drop(threads);
            thread::sleep(Duration::from_millis(5));
        }
        None
    }

    /// # Safety
    /// `image` must be `size` readable bytes that nothing else changes, and `install` may write only there.
    #[cfg(test)]
    pub(crate) unsafe fn assert_reversible(image: usize, size: usize, install: impl FnOnce()) {
        // SAFETY: caller.
        let copy = || unsafe { slice::from_raw_parts(image as *const u8, size) }.to_vec();
        let before = copy();
        install();
        let edits = mem::take(&mut journal().edits);
        assert!(!edits.is_empty() && copy() != before, "no recorded edit");
        assert_eq!(journal().problem, None);
        swap(&edits, false).unwrap();
        let changed = copy().iter().zip(&before).position(|(now, old)| now != old);
        assert_eq!(changed, None, "offset of a write that bypasses `hot::edit`");
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        fn new_journal() -> Journal {
            Journal {
                edits: Vec::new(),
                keep: false,
                skipped: Vec::new(),
                problem: None,
            }
        }

        #[test]
        fn repeated_edits_keep_the_first_original() {
            let mut journal = new_journal();
            journal.add(100, &[1, 2], &[3, 4]);
            journal.add(100, &[3, 4], &[5, 6]);
            assert_eq!(
                (&journal.edits[0].old[..], &journal.edits[0].new[..]),
                (&[1, 2][..], &[5, 6][..])
            );
            journal.add(100, &[5, 6], &[1, 2]);
            assert!(journal.edits.is_empty() && journal.problem.is_none());
            // A kept group's place stays known, also while it holds the original bytes.
            journal.keep = true;
            journal.add(100, &[1, 2], &[1, 2]);
            assert_eq!(journal.edits.len(), 1);
        }

        #[test]
        fn watcher_starts_with_the_first_window_message() {
            use windows_sys::Win32::UI::WindowsAndMessaging::{DispatchMessageW, GetMessageW, MSG};

            let waits = || WAITING.lock().unwrap().is_some();
            watch_later(std::env::temp_dir(), PathBuf::new());
            assert!(waits());
            let mut message = MSG::default();
            // SAFETY: the message loop of a game, on the thread of the timer.
            unsafe {
                GetMessageW(&raw mut message, ptr::null_mut(), 0, 0);
                DispatchMessageW(&raw const message);
            }
            assert!(!waits());
        }

        #[test]
        fn partial_overlap_stops_reloads() {
            let mut journal = new_journal();
            journal.add(100, &[1, 2], &[3, 4]);
            journal.add(102, &[1, 2], &[3, 4]);
            assert!(journal.problem.is_none());
            journal.add(101, &[4, 3], &[0, 0]);
            assert!(journal.problem.is_some());
        }

        #[test]
        fn a_stack_starts_above_its_guard_page() {
            use windows_sys::Win32::System::Memory::{MEM_RESERVE, PAGE_GUARD, VirtualAlloc};

            const PAGE: usize = 0x1000;
            // SAFETY: new private memory, laid out like a stack: reserved, guard, used.
            let base = unsafe {
                let base = VirtualAlloc(ptr::null(), 3 * PAGE, MEM_RESERVE, PAGE_READWRITE);
                VirtualAlloc(base.byte_add(PAGE), PAGE, MEM_COMMIT, PAGE_READWRITE | PAGE_GUARD);
                VirtualAlloc(base.byte_add(2 * PAGE), PAGE, MEM_COMMIT, PAGE_READWRITE);
                base as usize
            };
            let end = base + 3 * PAGE;
            for (top, start) in [(8, 2 * PAGE), (PAGE + 8, 2 * PAGE), (2 * PAGE + 8, 2 * PAGE + 8)] {
                assert_eq!(used_stack(base + top), Some(base + start..end));
            }
        }

        #[test]
        fn swap_changes_all_edits_or_none() {
            let bytes = Box::leak(Box::new([1_u8, 2, 3, 4]));
            let at = bytes.as_ptr() as usize;
            let edit = |offset: usize, old: u8, new: u8| Edit {
                at: at + offset,
                old: vec![old],
                new: vec![new],
                keep: false,
            };
            // SAFETY: leaked memory that only this test uses.
            let now = || unsafe { (at as *const [u8; 4]).read_volatile() };
            assert!(swap(&[edit(0, 1, 9), edit(3, 7, 9)], true).is_err());
            assert_eq!(now(), [1, 2, 3, 4]);
            let edits = [edit(0, 1, 9), edit(3, 4, 8)];
            swap(&edits, true).unwrap();
            assert_eq!(now(), [9, 2, 3, 8]);
            swap(&edits, false).unwrap();
            assert_eq!(now(), [1, 2, 3, 4]);
        }

        #[test]
        fn waits_for_a_thread_that_returns_into_the_range() {
            // The word stands for a return address on the stack of a thread that is deep in a call.
            let marked = |address: usize, range: &[u8]| {
                let (ready, wait) = (std::sync::Barrier::new(2), std::sync::Barrier::new(2));
                thread::scope(|scope| {
                    scope.spawn(|| {
                        let word = std::hint::black_box([address; 4]);
                        ready.wait();
                        wait.wait();
                        std::hint::black_box(&word);
                    });
                    ready.wait();
                    // A stack of another test can hold an old address in the range for a moment.
                    let free = (0..20).any(|_| {
                        thread::sleep(Duration::from_millis(1));
                        Paused::all().outside(&[(range.as_ptr() as usize, range.len())])
                    });
                    wait.wait();
                    free
                })
            };
            // Leaked, because the test's own stack may hold the address of the range, but not one inside it.
            let range = |code: &[u8]| -> &'static [u8] { Box::leak(code.into()) };
            let (jump, call, pointer) = (
                range(&[0xE9, 0, 0, 0, 0]),
                range(&[0xE8, 0, 0, 0, 0]),
                range(&[0xFF, 0x15, 0, 0, 0, 0]),
            );
            for code in [jump, call, pointer] {
                let at = code.as_ptr() as usize;
                assert!(!marked(at + 2, code));
                assert!(marked(at, code));
                assert_eq!(marked(at + code.len(), code), code == jump);
            }
        }
    }
}
