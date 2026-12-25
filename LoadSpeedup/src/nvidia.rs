//! Starting DLSS loads the driver's settings, a file of 2 MB, seven times on the main thread, 0.15 to 0.2 seconds each.
//! Every part of DLSS makes its own session for that and only reads from it. This loads them once: later sessions use the
//! first one.
//!
//! The driver's functions come from `nvapi_QueryInterface(id)`. While DLSS starts, it is replaced in the export table of
//! `nvapi64.dll`, and the functions it returns get a small stub in front that swaps the session, their first argument.

use core::{arch::naked_asm, ffi::c_void, mem, ptr};
use std::{
    collections::HashMap,
    sync::{
        Mutex, PoisonError,
        atomic::{AtomicU32, AtomicUsize, Ordering},
    },
    time::Instant,
};

use windows_sys::Win32::System::{
    Diagnostics::Debug::IMAGE_NT_HEADERS64,
    LibraryLoader::{GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW},
    Memory::{
        MEM_COMMIT, MEM_RESERVE, PAGE_EXECUTE_READ, PAGE_EXECUTE_READWRITE, PAGE_READWRITE, VirtualAlloc,
        VirtualProtect,
    },
    SystemServices::{IMAGE_DOS_HEADER, IMAGE_EXPORT_DIRECTORY},
    Threading::GetCurrentThreadId,
};
use windows_sys::w;

use crate::patch::{self, Redirect};

/// `bool (Renderer*)`: starts DLSS and stores whether it is available.
type Start = unsafe extern "system" fn(*mut c_void) -> u8;
type Query = unsafe extern "system" fn(u32) -> usize;
type Session = unsafe extern "system" fn(usize) -> i32;

const START: usize = 0x40b_d270;
const START_CALL: usize = 0x407_1b12;

/// `NvAPI_DRS_LoadSettings` and `NvAPI_DRS_DestroySession`.
const LOAD: u32 = 0x375d_bd6b;
const DESTROY: u32 = 0xdad9_cff8;
/// Functions that change settings: `SetSetting` (2), `SaveSettings`, `CreateProfile`, `CreateApplication`,
/// `RestoreAllDefaults`, `RestoreProfileDefault`, `DeleteProfileSetting`. DLSS never asked for one. If it does, nothing
/// is shared from then on.
const WRITERS: [u32; 8] = [
    0x577d_d202,
    0x8a2c_f5f5,
    0xfcbc_7e14,
    0xcc17_6068,
    0x4347_a9de,
    0x5927_b094,
    0xfa5f_6134,
    0xe4a2_6362,
];

const STUB_LEN: usize = 32;
const STUBS_SIZE: usize = 0x4000;

static GAME_START: AtomicUsize = AtomicUsize::new(0);
static QUERY: AtomicUsize = AtomicUsize::new(0);
static REAL_LOAD: AtomicUsize = AtomicUsize::new(0);
static REAL_DESTROY: AtomicUsize = AtomicUsize::new(0);
/// The thread that starts DLSS, 0 if none does. Only its sessions are shared.
static OWNER: AtomicU32 = AtomicU32::new(0);
static SESSIONS: Sessions = Sessions::new();
static SAVED: AtomicU32 = AtomicU32::new(0);
static STUBS: Mutex<Option<HashMap<usize, usize>>> = Mutex::new(None);

/// Sessions that use the settings of another one. Read without a lock, because every driver function asks.
struct Sessions {
    loaded: AtomicUsize,
    empty: [AtomicUsize; 16],
}

impl Sessions {
    const fn new() -> Self {
        Self {
            loaded: AtomicUsize::new(0),
            empty: [const { AtomicUsize::new(0) }; 16],
        }
    }

    /// The session that has the settings of `session`; anything else stays as it is.
    fn resolve(&self, session: usize) -> usize {
        if session != 0 && self.empty.iter().any(|empty| empty.load(Ordering::Acquire) == session) {
            self.loaded.load(Ordering::Acquire)
        } else {
            session
        }
    }

    /// Lets `session` use the loaded one, if there is one and it is another.
    fn share(&self, session: usize) -> bool {
        let loaded = self.loaded.load(Ordering::Acquire);
        session != 0
            && loaded != 0
            && loaded != session
            && (self.resolve(session) != session
                || self.empty.iter().any(|empty| {
                    empty
                        .compare_exchange(0, session, Ordering::AcqRel, Ordering::Acquire)
                        .is_ok()
                }))
    }

    fn forget(&self, session: usize) {
        for empty in &self.empty {
            let _ = empty.compare_exchange(session, 0, Ordering::AcqRel, Ordering::Acquire);
        }
    }
}

/// # Safety
/// `base` must be the supported executable, and its code must not have started.
pub(crate) unsafe fn install(base: usize) -> Result<(), patch::Error> {
    GAME_START.store(base.wrapping_add(START), Ordering::Relaxed);
    // SAFETY: same signature (caller for the rest).
    unsafe {
        patch::redirect(&[Redirect {
            at: base.wrapping_add(START_CALL),
            expected: base.wrapping_add(START),
            replacement: start as *const () as usize,
        }])
    }
}

unsafe extern "system" fn start(renderer: *mut c_void) -> u8 {
    let started = Instant::now();
    // SAFETY: loads the driver's library from the system folder, or nothing. DLSS loads it too.
    let export = unsafe {
        let module = LoadLibraryExW(w!("nvapi64.dll"), ptr::null_mut(), LOAD_LIBRARY_SEARCH_SYSTEM32) as usize;
        Export::replace(module, query as *const () as usize)
    };
    if export.is_some() {
        // SAFETY: always works.
        OWNER.store(unsafe { GetCurrentThreadId() }, Ordering::Release);
    }
    // SAFETY: the game's own call.
    let result = unsafe { mem::transmute::<usize, Start>(GAME_START.load(Ordering::Relaxed))(renderer) };
    OWNER.store(0, Ordering::Release);
    let replaced = export.is_some();
    if let Some(export) = export {
        // SAFETY: the library stays loaded, the renderer uses it.
        unsafe { export.write(export.original) };
    }
    crate::log(format_args!(
        "dlss: started in {} ms, replaced {replaced}, {} loads of the driver settings saved",
        started.elapsed().as_millis(),
        SAVED.load(Ordering::Relaxed),
    ));
    result
}

/// An entry of an export table.
struct Export {
    entry: *mut u32,
    original: u32,
}

impl Export {
    /// Makes the export table of `nvapi64.dll` return `replacement`.
    ///
    /// # Safety
    /// `module` must be a loaded library or 0; `replacement` must have the signature of `nvapi_QueryInterface`.
    unsafe fn replace(module: usize, replacement: usize) -> Option<Self> {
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
            let functions = module.checked_add(table.AddressOfFunctions as usize)? as *mut u32;
            let entry = (0..table.NumberOfFunctions as usize)
                .map(|index| functions.wrapping_add(index))
                .find(|&entry| ptr::read(entry) == offset)?;
            let export = Self {
                entry,
                original: offset,
            };
            QUERY.store(real, Ordering::Release);
            let stub = allocate_above(module)?;
            write_stub(stub, replacement, 0);
            let mut previous = 0;
            VirtualProtect(stub as *const c_void, STUB_LEN, PAGE_EXECUTE_READ, &raw mut previous);
            (previous != 0 && export.write(u32::try_from(stub.checked_sub(module)?).ok()?)).then_some(export)
        }
    }

    /// # Safety
    /// The library must still be loaded.
    unsafe fn write(&self, offset: u32) -> bool {
        let mut protection = 0;
        // SAFETY: an entry of a loaded library (caller); aligned, so other threads see the old or the new value.
        unsafe {
            if VirtualProtect(self.entry.cast(), 4, PAGE_READWRITE, &raw mut protection) == 0 {
                return false;
            }
            ptr::write_volatile(self.entry, offset);
            VirtualProtect(self.entry.cast(), 4, protection, &raw mut protection);
        }
        true
    }
}

/// Memory an export table of `module` can point at: at most 4 GB above it.
fn allocate_above(module: usize) -> Option<usize> {
    (1..0xf000_usize).step_by(16).find_map(|step| {
        let at = module.checked_add(step.checked_mul(0x1_0000)?)?;
        // SAFETY: asks for new memory; null if the address is taken.
        let memory = unsafe { VirtualAlloc(at as *const c_void, STUB_LEN, MEM_RESERVE | MEM_COMMIT, PAGE_READWRITE) };
        (!memory.is_null()).then_some(memory as usize)
    })
}

/// `mov rax, target; mov r11, through; jmp r11`, or only the jump to `target` if there is nothing to go through.
///
/// # Safety
/// `at` must be `STUB_LEN` writable bytes.
unsafe fn write_stub(at: usize, target: usize, through: usize) {
    let mut code = [0xcc_u8; STUB_LEN];
    let bytes = [0x48, 0xb8]
        .into_iter()
        .chain(target.to_le_bytes())
        .chain([0x49, 0xbb])
        .chain(if through == 0 { target } else { through }.to_le_bytes())
        .chain([0x41, 0xff, 0xe3]);
    for (to, byte) in code.iter_mut().zip(bytes) {
        *to = byte;
    }
    // SAFETY: writable (caller).
    unsafe { ptr::write_unaligned(at as *mut [u8; STUB_LEN], code) };
}

/// Replaces `nvapi_QueryInterface` while DLSS starts.
unsafe extern "system" fn query(id: u32) -> usize {
    // SAFETY: the driver's own function.
    let real = unsafe { mem::transmute::<usize, Query>(QUERY.load(Ordering::Acquire))(id) };
    if WRITERS.contains(&id) && OWNER.swap(0, Ordering::AcqRel) != 0 {
        crate::log(format_args!("dlss: stopped sharing, {id:x} changes settings"));
    }
    match id {
        _ if real == 0 => 0,
        LOAD => {
            REAL_LOAD.store(real, Ordering::Release);
            load as *const () as usize
        }
        DESTROY => {
            REAL_DESTROY.store(real, Ordering::Release);
            destroy as *const () as usize
        }
        _ => stub_for(real).unwrap_or(real),
    }
}

/// Code that swaps the session and continues at `real`.
fn stub_for(real: usize) -> Option<usize> {
    static MEMORY: AtomicUsize = AtomicUsize::new(0);
    let mut stubs = STUBS.lock().unwrap_or_else(PoisonError::into_inner);
    let stubs = stubs.get_or_insert_default();
    if let Some(&stub) = stubs.get(&real) {
        return Some(stub);
    }
    if MEMORY.load(Ordering::Relaxed) == 0 {
        // SAFETY: asks for new memory; null if that fails.
        let memory = unsafe {
            VirtualAlloc(
                ptr::null(),
                STUBS_SIZE,
                MEM_RESERVE | MEM_COMMIT,
                PAGE_EXECUTE_READWRITE,
            )
        };
        MEMORY.store(memory as usize, Ordering::Relaxed);
    }
    let offset = stubs
        .len()
        .checked_mul(STUB_LEN)
        .filter(|&offset| offset < STUBS_SIZE)?;
    let stub = MEMORY
        .load(Ordering::Relaxed)
        .checked_add(offset)
        .filter(|&stub| stub != offset)?;
    // SAFETY: an unused part of our own memory.
    unsafe { write_stub(stub, real, swap_session as *const () as usize) };
    stubs.insert(real, stub);
    Some(stub)
}

/// Continues at `rax` with every argument unchanged, except a session that uses the settings of another.
#[unsafe(naked)]
unsafe extern "system" fn swap_session() {
    naked_asm!(
        "push rax",
        "push rdx",
        "push r8",
        "push r9",
        "sub rsp, 0x68",
        "movaps [rsp + 0x20], xmm0",
        "movaps [rsp + 0x30], xmm1",
        "movaps [rsp + 0x40], xmm2",
        "movaps [rsp + 0x50], xmm3",
        "call {resolve}",
        "mov rcx, rax",
        "movaps xmm0, [rsp + 0x20]",
        "movaps xmm1, [rsp + 0x30]",
        "movaps xmm2, [rsp + 0x40]",
        "movaps xmm3, [rsp + 0x50]",
        "add rsp, 0x68",
        "pop r9",
        "pop r8",
        "pop rdx",
        "pop rax",
        "jmp rax",
        resolve = sym resolve,
    );
}

/// Whether this thread is starting DLSS.
fn sharing() -> bool {
    // SAFETY: always works.
    OWNER.load(Ordering::Acquire) == unsafe { GetCurrentThreadId() }
}

extern "system" fn resolve(session: usize) -> usize {
    SESSIONS.resolve(session)
}

/// Replaces `NvAPI_DRS_LoadSettings`.
unsafe extern "system" fn load(session: usize) -> i32 {
    if sharing() && SESSIONS.share(session) {
        SAVED.fetch_add(1, Ordering::Relaxed);
        return 0;
    }
    SESSIONS.forget(session);
    // SAFETY: the driver's own function.
    let status = unsafe { mem::transmute::<usize, Session>(REAL_LOAD.load(Ordering::Acquire))(session) };
    if status == 0 && sharing() {
        let _ = SESSIONS
            .loaded
            .compare_exchange(0, session, Ordering::AcqRel, Ordering::Acquire);
    }
    status
}

/// Replaces `NvAPI_DRS_DestroySession`. The session the others use stays until the game exits.
unsafe extern "system" fn destroy(session: usize) -> i32 {
    if session != 0 && session == SESSIONS.loaded.load(Ordering::Acquire) {
        return 0;
    }
    SESSIONS.forget(session);
    // SAFETY: the driver's own function.
    unsafe { mem::transmute::<usize, Session>(REAL_DESTROY.load(Ordering::Acquire))(session) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shares_the_first_session() {
        let sessions = Sessions::new();
        assert!(!sessions.share(1), "nothing loaded yet");
        sessions.loaded.store(1, Ordering::Release);
        assert!(!sessions.share(1), "reloading the first one is real");
        assert!(sessions.share(2));
        assert_eq!([0, 1, 2, 3].map(|session| sessions.resolve(session)), [0, 1, 1, 3]);
        sessions.forget(2);
        assert_eq!(sessions.resolve(2), 2);
        for session in 10..26 {
            assert!(sessions.share(session));
        }
        assert!(!sessions.share(26), "full: loads its own");
        assert!(sessions.share(10), "already shared");
    }

    #[test]
    fn stub_keeps_the_other_arguments() {
        extern "system" fn target(session: usize, x: f64, third: usize, y: f32, fifth: usize, sixth: usize) -> usize {
            assert_eq!((x, y), (2.5, 4.5));
            session * 1000 + third * 100 + fifth * 10 + sixth
        }
        SESSIONS.loaded.store(7, Ordering::Release);
        assert!(SESSIONS.share(5));
        let stub = stub_for(target as *const () as usize).unwrap();
        assert_eq!(stub_for(target as *const () as usize), Some(stub));
        // SAFETY: the stub continues at `target`.
        let call: extern "system" fn(usize, f64, usize, f32, usize, usize) -> usize = unsafe { mem::transmute(stub) };
        assert_eq!(call(5, 2.5, 3, 4.5, 2, 1), 7321);
        assert_eq!(call(6, 2.5, 3, 4.5, 2, 1), 6321);
    }

    /// Changes the export table of a loaded library and restores it.
    #[test]
    fn replaces_and_restores_the_export() {
        extern "system" fn ours(id: u32) -> usize {
            id as usize + 1
        }
        // SAFETY: the library stays loaded; the replacement has the right signature.
        unsafe {
            let module = LoadLibraryExW(w!("nvapi64.dll"), ptr::null_mut(), LOAD_LIBRARY_SEARCH_SYSTEM32);
            if module.is_null() {
                return;
            }
            let find = || GetProcAddress(module, c"nvapi_QueryInterface".as_ptr().cast()).unwrap() as usize;
            let real = find();
            let export = Export::replace(module as usize, ours as *const () as usize).unwrap();
            assert_ne!(find(), real);
            assert_eq!(mem::transmute::<usize, Query>(find())(41), 42);
            assert!(export.write(export.original));
            assert_eq!(find(), real);
        }
    }
}
