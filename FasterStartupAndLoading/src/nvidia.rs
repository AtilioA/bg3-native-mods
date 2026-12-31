//! Starting DLSS loads the driver's settings, a file of 2 MB, seven times on the main thread, 0.15 to 0.2 seconds each.
//! Every part of DLSS makes its own session for that and only reads from it. This loads them once: later sessions of the
//! thread that starts DLSS use the first one.
//!
//! The driver's functions come from `nvapi_QueryInterface(id)`. It is replaced in the export table of `nvapi64.dll`, and
//! stays replaced, because the parts of DLSS also ask for functions after the start. Only the functions that load, read
//! and destroy settings are wrapped. If anyone asks for a function that is not known here, it may need or change the
//! settings, so all sessions then load their own.

use core::{cell::Cell, ffi::c_void, mem, ptr};
use std::{
    sync::{
        Mutex, MutexGuard, PoisonError,
        atomic::{AtomicUsize, Ordering},
    },
    time::Instant,
};

use windows_sys::Win32::System::{
    Diagnostics::Debug::IMAGE_NT_HEADERS64,
    LibraryLoader::{GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW},
    SystemServices::{IMAGE_DOS_HEADER, IMAGE_EXPORT_DIRECTORY},
    Threading::GetCurrentThreadId,
};
use windows_sys::w;

use crate::{
    Game, hot,
    patch::{self, Redirect},
};

/// `bool (Renderer*)`: starts DLSS and stores whether it is available.
type Start = unsafe extern "system" fn(*mut c_void) -> u8;
type Query = unsafe extern "system" fn(u32) -> usize;
type Initialize = unsafe extern "system" fn() -> i32;
type Session = unsafe extern "system" fn(usize) -> i32;
/// No function has more arguments; newer drivers have a fifth one in `GetSetting`. Those it does not have are passed on
/// unread.
type Read = unsafe extern "system" fn(usize, usize, usize, usize, usize, usize, usize, usize) -> i32;

const INITIALIZE: u32 = 0x0150_e828;
/// `NvAPI_DRS_LoadSettings` and `NvAPI_DRS_DestroySession`.
const LOAD: u32 = 0x375d_bd6b;
const DESTROY: u32 = 0xdad9_cff8;
/// `NvAPI_DRS_GetBaseProfile`, `GetSetting`, `FindApplicationByName` and `GetProfileInfo`: the session comes first. The
/// first writes a profile to its second argument, the third to its third. The others read the profile in the second.
const READS: [u32; 4] = [0xda84_66a0, 0x73bf_8338, 0xeee5_66b2, 0x61cd_6fd6];
/// Everything else DLSS asked for. These never got a session that loaded settings.
const OTHERS: [u32; 18] = [
    INITIALIZE,
    0x0694_d52e, // makes a session
    0x2926_aaad,
    0x2ddf_b66e,
    0x33c7_358c,
    0x4b70_8b54,
    0x52b1_499a,
    0x5380_ad1a,
    0x593e_8644,
    0x5d63_7d8f,
    0x6086_bd93,
    0x842b_066e,
    0xa782_ea46,
    0xad29_8d3f,
    0xadd6_04d1,
    0xd826_5d24,
    0xe5ac_921f,
    0xf2c7_1d48,
];

/// Why a debug build cannot replace this in a running game.
pub(crate) const RESTART_ONLY: &str =
    "dlss_settings: the driver's export table leads to this copy from the start of DLSS on";

static GAME_START: AtomicUsize = AtomicUsize::new(0);
static QUERY: AtomicUsize = AtomicUsize::new(0);
static REAL_LOAD: AtomicUsize = AtomicUsize::new(0);
static REAL_DESTROY: AtomicUsize = AtomicUsize::new(0);
static REAL_READS: [AtomicUsize; READS.len()] = [const { AtomicUsize::new(0) }; READS.len()];
/// Locked during every call that uses a session, so two threads never use the shared one at once.
static SESSIONS: Mutex<Sessions> = Mutex::new(Sessions::new());

thread_local! {
    /// Whether this thread is in a driver function that a wrapper called, with `SESSIONS` locked. If the driver calls
    /// back, it must get its own functions: locking again would never end.
    static IN_DRIVER: Cell<bool> = const { Cell::new(false) };
}

/// Runs a driver function while `SESSIONS` is locked.
fn driver(call: impl FnOnce() -> i32) -> i32 {
    IN_DRIVER.set(true);
    let status = call();
    IN_DRIVER.set(false);
    status
}

struct Sessions {
    /// The thread that starts DLSS, 0 if none does. Only its sessions are shared.
    owner: u32,
    /// Someone asked for a function that is not known.
    stopped: bool,
    /// The session with the settings, 0 if there is none. It stays until the game exits.
    loaded: usize,
    /// Sessions that use the settings of `loaded`, and whether they have their own by now.
    users: Vec<(usize, bool)>,
    /// Profiles of `loaded` that its users got. They are valid only there.
    profiles: Vec<usize>,
    saved: u32,
}

impl Sessions {
    const fn new() -> Self {
        Self {
            owner: 0,
            stopped: false,
            loaded: 0,
            users: Vec::new(),
            profiles: Vec::new(),
            saved: 0,
        }
    }

    /// The session that has the settings of `session`. `profile`: the one to read, or 0.
    fn resolve(&self, session: usize, profile: usize) -> usize {
        match self.users.iter().find(|user| user.0 == session) {
            Some((_, own)) if !own || self.profiles.contains(&profile) => self.loaded,
            _ => session,
        }
    }

    /// Lets `session` use the loaded one, if there is one and it is another.
    fn share(&mut self, session: usize) -> bool {
        if self.stopped || session == 0 || self.loaded == 0 || self.loaded == session {
            return false;
        }
        if !self.users.contains(&(session, false)) {
            self.users.push((session, false));
        }
        self.saved = self.saved.wrapping_add(1);
        true
    }

    fn forget(&mut self, session: usize) {
        self.users.retain(|user| user.0 != session);
    }
}

fn sessions() -> MutexGuard<'static, Sessions> {
    SESSIONS.lock().unwrap_or_else(PoisonError::into_inner)
}

/// # Safety
/// `game` must be verified.
pub(crate) unsafe fn install(game: &Game) -> Result<(), patch::Error> {
    let Game { base, build, .. } = *game;
    let (start_call, start_fn) = build.nvidia;
    GAME_START.store(base.wrapping_add(start_fn), Ordering::Relaxed);
    // SAFETY: same signature (caller for the rest).
    unsafe {
        patch::redirect(&[Redirect {
            at: base.wrapping_add(start_call),
            expected: base.wrapping_add(start_fn),
            replacement: start as *const () as usize,
        }])
    }
}

unsafe extern "system" fn start(renderer: *mut c_void) -> u8 {
    let started = Instant::now();
    if QUERY.load(Ordering::Acquire) == 0 {
        // SAFETY: loads the driver's library from the system folder, or nothing. DLSS loads it too. Initializing it
        // once more keeps the shared session valid until the game exits.
        unsafe {
            let module = LoadLibraryExW(w!("nvapi64.dll"), ptr::null_mut(), LOAD_LIBRARY_SEARCH_SYSTEM32) as usize;
            // The first write of this group comes after `install` has returned.
            hot::enter(Some(RESTART_ONLY));
            let replaced = replace_export(module, query as *const () as usize);
            hot::enter(None);
            if replaced.is_some() {
                let initialize = query(INITIALIZE);
                if initialize != 0 && function!(initialize => Initialize)() == 0 {
                    // `stopped` counts even if it was set before this.
                    sessions().owner = GetCurrentThreadId();
                }
            }
        }
    }
    // SAFETY: the game's own call.
    let result = unsafe { function!(GAME_START.load(Ordering::Relaxed) => Start)(renderer) };
    let mut sessions = sessions();
    sessions.owner = 0;
    crate::log::line(format_args!(
        "dlss: started in {} ms, {} loads of the driver settings saved, {} sessions still share them",
        started.elapsed().as_millis(),
        sessions.saved,
        sessions.users.len(),
    ));
    result
}

/// Makes the export table of `nvapi64.dll` return `replacement`. Returns the address of the entry, and its old value.
///
/// # Safety
/// `module` must be a loaded library or 0; `replacement` must have the signature of `nvapi_QueryInterface`.
unsafe fn replace_export(module: usize, replacement: usize) -> Option<(usize, u32)> {
    if module == 0 {
        return None;
    }
    // SAFETY: a loaded library has valid headers and tables.
    unsafe {
        let real = GetProcAddress(module as *mut c_void, c"nvapi_QueryInterface".as_ptr().cast())? as usize;
        let offset = u32::try_from(real.checked_sub(module)?).ok()?;
        let dos = ptr::read(module as *const IMAGE_DOS_HEADER);
        let headers = module.checked_add(usize::try_from(dos.e_lfanew).ok()?)? as *const IMAGE_NT_HEADERS64;
        let table = (*headers).OptionalHeader.DataDirectory.first()?.VirtualAddress;
        let table = ptr::read(module.checked_add(table as usize)? as *const IMAGE_EXPORT_DIRECTORY);
        let functions = module.checked_add(table.AddressOfFunctions as usize)? as *const u32;
        let entry = (0..table.NumberOfFunctions as usize)
            .map(|index| functions.wrapping_add(index))
            .find(|&entry| ptr::read(entry) == offset)? as usize;
        QUERY.store(real, Ordering::Release);
        let jump = patch::jump_above(module, replacement)?;
        let new = u32::try_from(jump.checked_sub(module)?).ok()?;
        patch::replace(&[(entry, &offset.to_le_bytes(), &new.to_le_bytes())]).ok()?;
        Some((entry, offset))
    }
}

/// Replaces `nvapi_QueryInterface`.
unsafe extern "system" fn query(id: u32) -> usize {
    // SAFETY: the driver's own function.
    let real = unsafe { function!(QUERY.load(Ordering::Acquire) => Query)(id) };
    if real == 0 || IN_DRIVER.get() {
        return real;
    }
    let wrappers: [Read; READS.len()] = [read::<0>, read::<1>, read::<2>, read::<3>];
    if let Some(((_, place), wrapper)) = READS
        .iter()
        .zip(&REAL_READS)
        .zip(wrappers)
        .find(|((read, _), _)| **read == id)
    {
        place.store(real, Ordering::Release);
        return wrapper as usize;
    }
    match id {
        LOAD => {
            REAL_LOAD.store(real, Ordering::Release);
            load as *const () as usize
        }
        DESTROY => {
            REAL_DESTROY.store(real, Ordering::Release);
            destroy as *const () as usize
        }
        _ => {
            if !OTHERS.contains(&id) {
                stop_sharing(id);
            }
            real
        }
    }
}

/// Lets every session load its own settings. Profiles they already have still lead to the shared ones.
fn stop_sharing(id: u32) {
    let mut sessions = sessions();
    if mem::replace(&mut sessions.stopped, true) {
        return;
    }
    let load = REAL_LOAD.load(Ordering::Acquire);
    for (user, own) in &mut sessions.users {
        // SAFETY: the driver's own function, for a session that asked for this and is not destroyed. `load` stored it
        // before it shared anything.
        *own = driver(|| unsafe { function!(load => Session)(*user) }) == 0;
    }
    crate::log::line(format_args!(
        "dlss: function {id:x} is not known, {} sessions loaded their own settings",
        sessions.users.iter().filter(|user| user.1).count()
    ));
}

/// Replaces the functions in `READS`.
unsafe extern "system" fn read<const N: usize>(
    session: usize,
    second: usize,
    third: usize,
    fourth: usize,
    fifth: usize,
    sixth: usize,
    seventh: usize,
    eighth: usize,
) -> i32 {
    let real = REAL_READS.get(N).map_or(0, |real| real.load(Ordering::Acquire));
    // SAFETY: the driver's own function, with the caller's arguments; `query` stored it before it returned this one.
    let call =
        |session| unsafe { function!(real => Read)(session, second, third, fourth, fifth, sixth, seventh, eighth) };
    if IN_DRIVER.get() {
        return call(session);
    }
    let mut sessions = sessions();
    let (profile, found) = match N {
        0 => (0, second),
        2 => (0, third),
        _ => (second, 0),
    };
    let target = sessions.resolve(session, profile);
    let status = driver(|| call(target));
    if status == 0 && target != session && found != 0 {
        // SAFETY: on success the driver has written a profile there.
        let profile = unsafe { ptr::read_unaligned(found as *const usize) };
        if !sessions.profiles.contains(&profile) {
            sessions.profiles.push(profile);
        }
    }
    status
}

/// Replaces `NvAPI_DRS_LoadSettings`.
unsafe extern "system" fn load(session: usize) -> i32 {
    // SAFETY: the driver's own function.
    let call = || unsafe { function!(REAL_LOAD.load(Ordering::Acquire) => Session)(session) };
    if IN_DRIVER.get() {
        return call();
    }
    let mut sessions = sessions();
    // SAFETY: always works.
    let sharing = sessions.owner == unsafe { GetCurrentThreadId() };
    if sharing && sessions.share(session) {
        return 0;
    }
    sessions.forget(session);
    let status = driver(call);
    if status == 0 && sharing && sessions.loaded == 0 {
        sessions.loaded = session;
    }
    status
}

/// Replaces `NvAPI_DRS_DestroySession`. The session the others use stays until the game exits.
unsafe extern "system" fn destroy(session: usize) -> i32 {
    // SAFETY: the driver's own function.
    let call = || unsafe { function!(REAL_DESTROY.load(Ordering::Acquire) => Session)(session) };
    if IN_DRIVER.get() {
        return call();
    }
    let mut sessions = sessions();
    if session != 0 && session == sessions.loaded {
        return 0;
    }
    sessions.forget(session);
    driver(call)
}

#[cfg(test)]
#[allow(clippy::arithmetic_side_effects, reason = "an overflow should fail the test")]
mod tests {
    use super::*;

    #[test]
    fn shares_the_first_session() {
        let mut sessions = Sessions::new();
        assert!(!sessions.share(1), "nothing loaded yet");
        sessions.loaded = 1;
        assert!(!sessions.share(1), "reloading the first one is real");
        assert!(sessions.share(2) && sessions.share(2));
        assert_eq!([0, 1, 2, 3].map(|session| sessions.resolve(session, 0)), [0, 1, 1, 3]);
        sessions.forget(2);
        assert_eq!(sessions.resolve(2, 0), 2);
    }

    #[test]
    fn profiles_stay_with_the_session_they_came_from() {
        let mut sessions = Sessions::new();
        sessions.loaded = 1;
        assert!(sessions.share(2));
        sessions.profiles.push(10);
        sessions.stopped = true;
        sessions.users[0].1 = true;
        assert_eq!([0, 10, 11].map(|profile| sessions.resolve(2, profile)), [2, 1, 2]);
        assert!(!sessions.share(3));
    }

    /// Changes the export table of a loaded library and restores it.
    #[test]
    fn replaces_and_restores_the_export() {
        extern "system" fn ours(id: u32) -> usize {
            id as usize + 1
        }
        let _one = ONE_DRIVER.lock();
        // SAFETY: the library stays loaded; the replacement has the right signature.
        unsafe {
            let module = LoadLibraryExW(w!("nvapi64.dll"), ptr::null_mut(), LOAD_LIBRARY_SEARCH_SYSTEM32);
            if module.is_null() {
                return;
            }
            let find = || GetProcAddress(module, c"nvapi_QueryInterface".as_ptr().cast()).unwrap() as usize;
            let real = find();
            let (entry, original) = replace_export(module as usize, ours as *const () as usize).unwrap();
            let new = (entry as *const [u8; 4]).read();
            assert_ne!(find(), real);
            assert_eq!(function!(find() => Query)(41), 42);
            patch::replace(&[(entry, &new, &original.to_le_bytes())]).unwrap();
            assert_eq!(find(), real);
        }
    }

    /// The tests change the same library and state.
    static ONE_DRIVER: Mutex<()> = Mutex::new(());
    /// What the stand-in for the driver was asked: the function, the session and the second argument.
    static ASKED: Mutex<Vec<(&str, usize, usize)>> = Mutex::new(Vec::new());

    fn asked() -> Vec<(&'static str, usize, usize)> {
        mem::take(&mut ASKED.lock().unwrap())
    }

    /// Session 9 has no settings.
    unsafe extern "system" fn driver_load(session: usize) -> i32 {
        ASKED.lock().unwrap().push(("load", session, 0));
        if session == 9 { -1 } else { 0 }
    }
    unsafe extern "system" fn driver_destroy(session: usize) -> i32 {
        ASKED.lock().unwrap().push(("destroy", session, 0));
        0
    }
    /// Writes the profile of a session, which is 100 more. A function that the driver asks for must be its own.
    #[rustfmt::skip]
    unsafe extern "system" fn driver_base(session: usize, out: usize, _: usize, _: usize, _: usize, _: usize, _: usize, _: usize) -> i32 {
        ASKED.lock().unwrap().push(("base", session, 0));
        // SAFETY: as the driver would, on this thread.
        assert_eq!(unsafe { query(LOAD) }, driver_load as *const () as usize);
        // SAFETY: the out-pointer of the test.
        unsafe { (out as *mut usize).write(session + 100) };
        0
    }
    #[rustfmt::skip]
    unsafe extern "system" fn driver_setting(session: usize, profile: usize, third: usize, fourth: usize, fifth: usize, sixth: usize, seventh: usize, eighth: usize) -> i32 {
        assert_eq!([third, fourth, fifth, sixth, seventh, eighth], [3, 4, 5, 6, 7, 8]);
        ASKED.lock().unwrap().push(("setting", session, profile));
        0
    }
    unsafe extern "system" fn driver_query(id: u32) -> usize {
        match id {
            LOAD => driver_load as *const () as usize,
            DESTROY => driver_destroy as *const () as usize,
            id if id == READS[0] => driver_base as *const () as usize,
            id if id == READS[1] => driver_setting as *const () as usize,
            3 => 0,
            _ => 1,
        }
    }

    /// What the parts of DLSS do while the game starts it.
    unsafe extern "system" fn game_start(renderer: *mut c_void) -> u8 {
        assert_eq!(renderer, ptr::dangling_mut());
        // SAFETY: functions of the stand-in driver or their wrappers, with the arguments of the driver.
        unsafe {
            let load = function!(query(LOAD) => Session);
            let destroy = function!(query(DESTROY) => Session);
            let base = function!(query(READS[0]) => Read);
            let setting = function!(query(READS[1]) => Read);
            let profile = |session| {
                let mut out = 0;
                assert_eq!(base(session, &raw mut out as usize, 0, 0, 0, 0, 0, 0), 0);
                out
            };
            let read_setting = |session, profile| assert_eq!(setting(session, profile, 3, 4, 5, 6, 7, 8), 0);
            assert_eq!((load(9), load(1), load(2), load(3)), (-1, 0, 0, 0));
            assert_eq!(
                asked(),
                [("load", 9, 0), ("load", 1, 0)],
                "the first that works is shared"
            );
            assert_eq!((profile(2), profile(4)), (101, 104));
            read_setting(2, 101);
            assert_eq!(asked(), [("base", 1, 0), ("base", 4, 0), ("setting", 1, 101)]);
            assert_eq!((destroy(1), destroy(2)), (0, 0));
            read_setting(2, 7);
            assert_eq!(asked(), [("destroy", 2, 0), ("setting", 2, 7)], "the shared one stays");

            assert_eq!((query(3), query(OTHERS[1])), (0, 1), "missing, and harmless");
            read_setting(3, 7);
            assert_eq!(asked(), [("setting", 1, 7)]);
            // A function that nobody knows may need the settings of its session.
            assert_eq!(query(0x1234), 1);
            read_setting(3, 7);
            read_setting(3, 101);
            assert_eq!(asked(), [("load", 3, 0), ("setting", 3, 7), ("setting", 1, 101)]);
            assert_eq!((query(0x1235), load(5)), (1, 0));
            assert_eq!(asked(), [("load", 5, 0)]);
        }
        1
    }

    #[test]
    fn dlss_loads_the_settings_once_until_an_unknown_function() {
        let _one = ONE_DRIVER.lock();
        QUERY.store(driver_query as *const () as usize, Ordering::Release);
        GAME_START.store(game_start as *const () as usize, Ordering::Relaxed);
        // SAFETY: always works.
        sessions().owner = unsafe { GetCurrentThreadId() };
        // SAFETY: the stand-in only compares the pointer.
        assert_eq!(unsafe { start(ptr::dangling_mut()) }, 1);
        assert_eq!(sessions().owner, 0);
        assert_eq!(asked(), []);
    }
}
