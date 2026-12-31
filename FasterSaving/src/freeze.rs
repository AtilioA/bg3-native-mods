//! Save-freeze optimizations for `bg3_dx11.exe` 4.78.54.485 and `Osiris.dll`.
//!
//! 1. Shortens the client's save fades (`0x42534f5`, `0x425300f`) from `0.4f` to `0.001f`.
//! 2. Runs `COsiris::Save` on a worker from snapshot entry and lends the bytes to the game's story file writer.
//! 3. Skips `GUID -> snprintf -> FixedString::Create` in the prepass for templates that are not cloned.
//! 4. Runs `esv::SaveSystem::Update` again at once when its state advances, instead of on the next tick.

use core::{
    cell::Cell,
    sync::atomic::{AtomicBool, AtomicUsize, Ordering},
};
use std::sync::{Condvar, Mutex, PoisonError};

use mod_core::{
    address::CALL,
    handover::{Handover, State},
};

use crate::{
    IDLE, function, hot, log,
    patch::{self, BytePatch, JUMP, Plan},
};

/// Client `ecl::GameStateSave` fade-in `0.4f` (`mov qword ptr [rbp-0x34], 0x3ecccccd`).
pub(crate) const FADE_IN_SITE: usize = 0x425_34f5;
pub(crate) const FADE_IN_STOCK: [u8; 8] = [0x48, 0xc7, 0x45, 0xcc, 0xcd, 0xcc, 0xcc, 0x3e];
const FADE_IN_FAST: [u8; 8] = [0x48, 0xc7, 0x45, 0xcc, 0x6f, 0x12, 0x83, 0x3a]; // 0.001f

/// Client `ecl::GameStateSave` fade-out `0.4f` (`mov qword ptr [rsp+0x30], 0x3ecccccd`).
pub(crate) const FADE_OUT_SITE: usize = 0x425_300f;
pub(crate) const FADE_OUT_STOCK: [u8; 9] = [0x48, 0xc7, 0x44, 0x24, 0x30, 0xcd, 0xcc, 0xcc, 0x3e];
const FADE_OUT_FAST: [u8; 9] = [0x48, 0xc7, 0x44, 0x24, 0x30, 0x6f, 0x12, 0x83, 0x3a]; // 0.001f

/// `call 0x2b27cc0` (`snapshot_2B27CC0`) inside `esv::SaveSystem::Update` (`0x2b26630`).
pub(crate) const SNAPSHOT_SITE: (usize, usize) = (0x2b2_6b6a, 0x2b2_7cc0);
/// `call qword ptr [rip + 0x279fcdf]` (`COsiris::Save`) inside `StorySave_2AABA50` (inline branch).
pub(crate) const OSIRIS_SAVE_IAT_SITE: usize = 0x2aa_bcf3;
pub(crate) const OSIRIS_SAVE_IAT_STOCK: [u8; 6] = [0xff, 0x15, 0xdf, 0xfc, 0x79, 0x02];
/// `call qword ptr [rip + 0x1a2a84d]` (`COsiris::Save`) inside `StorySave` helper (hot file branch).
pub(crate) const OSIRIS_SAVE_IAT_SITE2: usize = 0x382_1185;
pub(crate) const OSIRIS_SAVE_IAT_STOCK2: [u8; 6] = [0xff, 0x15, 0x4d, 0xa8, 0xa2, 0x01];
/// `call 0x2b26630` inside `esv::SaveSystem` tick handler (`0x238bc40`).
pub(crate) const SAVE_UPDATE_SITE: (usize, usize) = (0x238_bcae, 0x2b2_6630);
/// `call 0x2b2c510` at the end of State 1 (immediately before setting `[r14+0xe4] = 2`).
pub(crate) const STATE1_EMIT_SITE: (usize, usize) = (0x2b2_7077, 0x2b2_c510);
pub(crate) const STORY_SITE: (usize, usize) = (0x2b2_8af2, 0x2aa_ba50);
pub(crate) const OSIRIS_SAVE_IAT: usize = 0x524_b9d8;
const FILE_VTABLE: usize = 0x587_6dc8;
const INLINE_VTABLE: usize = 0x587_6de8;
pub(crate) const STORY_VIEW_SITE: usize = 0x382_11a8;
pub(crate) const STORY_VIEW_STOCK: [u8; 12] = [0x48, 0x8b, 0x75, 0x20, 0x48, 0x8b, 0x55, 8, 0x48, 3, 0x55, 0x18];
pub(crate) const STORY_WRITE_SITE: usize = 0x382_11e3;
pub(crate) const STORY_WRITE_STOCK: [u8; 25] = [
    0x4c, 0x8b, 0xc6, 0x48, 0x8b, 0xcf, 0xe8, 0x42, 0x54, 0x96, 0, 0x48, 0x8b, 0xf0, 0x4c, 0x89, 0x27, 0x48, 0x3b,
    0x75, 0x20, 0x40, 0x0f, 0x94, 0xc6,
];

/// Character prepass `mov rdx,[rcx+0x20]; mov rcx,[rcx+0x28]; call 0x107d740` (13 bytes).
pub(crate) const CHAR_PREPASS_SKIP_SITE: usize = 0x35e_7950;
pub(crate) const CHAR_PREPASS_STOCK: [u8; 13] = [
    0x48, 0x8b, 0x51, 0x20, 0x48, 0x8b, 0x49, 0x28, 0xe8, 0xe3, 0x5d, 0xa9, 0xfd,
];
const CHAR_PREPASS_NULL_FS: usize = 0x35e_7a0f;

/// Item prepass `mov rdx,[rcx+0x20]; mov rcx,[rcx+0x28]; call 0x107d740` (13 bytes).
pub(crate) const ITEM_PREPASS_SKIP_SITE: usize = 0x30b_fb2a;
pub(crate) const ITEM_PREPASS_STOCK: [u8; 13] = [
    0x48, 0x8b, 0x51, 0x20, 0x48, 0x8b, 0x49, 0x28, 0xe8, 0x09, 0xdc, 0xfb, 0xfd,
];
const ITEM_PREPASS_NULL_FS: usize = 0x30b_fbe9;

const G_STORY_MGR_RVA: usize = 0x603_d2d8;
const OSI_SMARTBUF_CTOR: usize = 0x33c90;
const OSI_SMARTBUF_DTOR: usize = 0x33c30;
pub(crate) const OSI_SAVE_FN: usize = 0x447c0;
const OSI_INITIAL_CAP: usize = 64 * 1024 * 1024;
const OSI_FLUSH_THRESHOLD: u64 = 0x10000;

static ZERO_COPY: AtomicBool = AtomicBool::new(false);
static GAME: AtomicUsize = AtomicUsize::new(0);
static OSIRIS: AtomicUsize = AtomicUsize::new(0);

thread_local! {
    static STATE_ADVANCED: Cell<bool> = const { Cell::new(false) };
}

type SnapshotFn = unsafe extern "system" fn(*mut u8, *mut u8, *mut u8);
type SaveUpdateFn = unsafe extern "system" fn(*mut u8, *mut u8);
type State1EmitFn = unsafe extern "system" fn(*mut u8, *mut u8);
type OsirisSaveFn = unsafe extern "system" fn(*mut u8, *mut OsiSmartBuf, u8, u8) -> u8;
type OsiSmartBufCtorFn = unsafe extern "system" fn(*mut OsiSmartBuf, *mut VecOsiFile, u8, u64, u8) -> *mut OsiSmartBuf;
type OsiSmartBufDtorFn = unsafe extern "system" fn(*mut OsiSmartBuf);

/// Exact `Osiris.dll` `COsiSmartBuf` layout prefix (zero-initialized, `0x60` bytes covers all fields).
#[repr(C, align(8))]
struct OsiSmartBuf {
    raw: [u8; 0x60],
}

#[repr(C)]
struct OsiFileVtable {
    dtor: unsafe extern "system" fn(*mut VecOsiFile, u32) -> *mut VecOsiFile,
    is_valid: unsafe extern "system" fn(*mut VecOsiFile) -> u8,
    write: unsafe extern "system" fn(*mut VecOsiFile, *const u8, usize) -> usize,
    read: unsafe extern "system" fn(*mut VecOsiFile, *mut u8, usize) -> usize,
}

#[repr(C)]
struct VecOsiFile {
    vtable: *const OsiFileVtable,
    buf: Vec<u8>,
    failed: bool,
}

unsafe extern "system" fn vec_dtor(this: *mut VecOsiFile, _: u32) -> *mut VecOsiFile {
    this
}
unsafe extern "system" fn vec_read(_: *mut VecOsiFile, _: *mut u8, _: usize) -> usize {
    0
}
unsafe extern "system" fn vec_write(this: *mut VecOsiFile, data: *const u8, len: usize) -> usize {
    if this.is_null() || data.is_null() || len == 0 {
        return 0;
    }
    // SAFETY: `COsiSmartBuf` holds exclusive access to `this` on the worker thread.
    unsafe {
        let buf = &mut (*this).buf;
        if buf.try_reserve(len).is_err() {
            (*this).failed = true;
            return 0;
        }
        buf.extend_from_slice(core::slice::from_raw_parts(data, len));
    }
    len
}
unsafe extern "system" fn vec_is_valid(_: *mut VecOsiFile) -> u8 {
    1
}

static VEC_VTABLE: OsiFileVtable = OsiFileVtable {
    dtor: vec_dtor,
    is_valid: vec_is_valid,
    write: vec_write,
    read: vec_read,
};

static WORK: Handover = Handover {
    state: Mutex::new(State::new()),
    wake: Condvar::new(),
};

fn osiris_worker_loop() {
    while let Some((osiris_ptr, buf)) = WORK.next(IDLE, hot::retired) {
        let mut file = VecOsiFile {
            vtable: &raw const VEC_VTABLE,
            buf,
            failed: false,
        };
        let mut smart = OsiSmartBuf { raw: [0; 0x60] };
        let osi_base = OSIRIS.load(Ordering::Acquire);
        // SAFETY: the snapshot owns COsiris until join. Save already calls Finalize at 44aaf.
        let ok = unsafe {
            let ctor = function!(osi_base.wrapping_add(OSI_SMARTBUF_CTOR) => OsiSmartBufCtorFn);
            let save = function!(osi_base.wrapping_add(OSI_SAVE_FN) => OsirisSaveFn);
            let dtor = function!(osi_base.wrapping_add(OSI_SMARTBUF_DTOR) => OsiSmartBufDtorFn);
            ctor(&raw mut smart, &raw mut file, 0, OSI_FLUSH_THRESHOLD, 0);
            let ok = save(osiris_ptr as *mut u8, &raw mut smart, 0, 0) != 0;
            dtor(&raw mut smart);
            ok
        };
        WORK.finish(file.buf, ok && !file.failed);
    }
}

unsafe fn kick_osiris_snapshot(base: usize, request: *mut u8) -> bool {
    if request.is_null()
        // SAFETY: mirror the globals and story gates at 2b281c1, 2b281cb and 2b28ac1.
        || unsafe { request.cast::<usize>().read_unaligned() == 0 || request.add(0xe0).read() & 0x0c != 4 }
    {
        return false;
    }
    // SAFETY: story manager -> wrapper -> COsiris at 2b28aeb, 2aabb09 and 3821181.
    let mgr = unsafe { *(base.wrapping_add(G_STORY_MGR_RVA) as *const usize) };
    if mgr == 0 {
        return false;
    }
    // SAFETY: the live story manager owns the wrapper.
    let wrapper = unsafe { *(mgr as *const usize) };
    if wrapper == 0 {
        return false;
    }
    // SAFETY: the wrapper holds COsiris at +0x10.
    let osiris = unsafe { *(wrapper.wrapping_add(0x10) as *const usize) };
    WORK.request(osiris)
}

#[derive(Clone, Copy)]
struct StoryBytes {
    osiris: usize,
    data: *const u8,
    len: usize,
}

thread_local! {
    static OWNS_SNAPSHOT: Cell<bool> = const { Cell::new(false) };
    static STORY_BYTES: Cell<Option<StoryBytes>> = const { Cell::new(None) };
}

unsafe extern "system" fn story_hook(mgr: *mut u8, visitor: *mut u8, path: *mut u8) -> u8 {
    type StoryFn = unsafe extern "system" fn(*mut u8, *mut u8, *mut u8) -> u8;
    // Join before either smart-buffer constructor writes Osiris.dll's global error flag at 33dbb.
    let mut st = WORK.join();
    let bytes = if OWNS_SNAPSHOT.get() {
        let ready = st.ok && !st.buf.is_empty();
        st.ok = false;
        ready.then(|| StoryBytes {
            osiris: st.owner,
            data: st.buf.as_ptr(),
            len: st.buf.len(),
        })
    } else {
        None
    };
    drop(st);
    let previous = STORY_BYTES.replace(bytes);
    // SAFETY: stock saves synchronously; owner remains reserved until snapshot exit, even after a miss.
    let result = unsafe {
        let story = function!(GAME.load(Ordering::Acquire).wrapping_add(STORY_SITE.1) => StoryFn);
        story(mgr, visitor, path)
    };
    STORY_BYTES.set(previous);
    result
}

/// Plans the save-freeze optimizations in `bg3_dx11.exe` at `base`.
pub(crate) fn install(plan: &mut Plan, base: usize, osiris: Option<usize>, instant_fade: bool) {
    GAME.store(base, Ordering::Release);
    if instant_fade {
        // SAFETY: PE build guard verified `bg3_dx11.exe` 4.78.54.485; the plan verifies stock bytes.
        let result = unsafe {
            plan.bytes(&[
                BytePatch {
                    at: base.wrapping_add(FADE_IN_SITE),
                    expected: &FADE_IN_STOCK,
                    replacement: &FADE_IN_FAST,
                },
                BytePatch {
                    at: base.wrapping_add(FADE_OUT_SITE),
                    expected: &FADE_OUT_STOCK,
                    replacement: &FADE_OUT_FAST,
                },
            ])
        };
        plan.check("instant fade", result);
    }
    install_fast_prepass(plan, base);
    // SAFETY: PE build verified; the plan checks each original call target.
    let snapshot = unsafe {
        plan.calls(
            base,
            &[(SNAPSHOT_SITE.0, SNAPSHOT_SITE.1, snapshot_hook as *const ())],
            None,
        )
    };
    if plan.check("snapshot", snapshot) {
        install_parallel_osiris(plan, base, osiris);
        let calls = [
            (STATE1_EMIT_SITE.0, STATE1_EMIT_SITE.1, state1_emit_hook as *const ()),
            (SAVE_UPDATE_SITE.0, SAVE_UPDATE_SITE.1, save_update_hook as *const ()),
        ];
        // SAFETY: both sites are verified in the pinned server update path.
        let result = unsafe { plan.calls(base, &calls, None) };
        plan.check("same tick", result);
    }
}

fn install_parallel_osiris(plan: &mut Plan, base: usize, osiris: Option<usize>) {
    let Some(osi) = osiris else {
        log::line(format_args!("parallel story: unknown Osiris.dll"));
        return;
    };
    // SAFETY: do not bypass an alternate import or assume the wrong file layout.
    if unsafe { (base.wrapping_add(OSIRIS_SAVE_IAT) as *const usize).read() } != osi.wrapping_add(OSI_SAVE_FN) {
        log::line(format_args!("parallel story: unexpected Save import"));
        return;
    }
    OSIRIS.store(osi, Ordering::Release);
    let hook = osiris_save_hook as *const () as usize;
    for (site, stock) in [
        (OSIRIS_SAVE_IAT_SITE, OSIRIS_SAVE_IAT_STOCK),
        (OSIRIS_SAVE_IAT_SITE2, OSIRIS_SAVE_IAT_STOCK2),
    ] {
        // SAFETY: the hook forwards to the unchanged IAT unless `story_hook` lent it bytes.
        let result = unsafe { plan.sequence(base.wrapping_add(site), &stock, hook, CALL) };
        if !plan.check("parallel story", result) {
            return;
        }
    }
    // SAFETY: PE build verified; the plan checks the original call target.
    let story = unsafe { plan.calls(base, &[(STORY_SITE.0, STORY_SITE.1, story_hook as *const ())], None) };
    if !plan.check("story", story) {
        return;
    }
    // SAFETY: verify the exact file-view loads and stock write/length check before lending bytes.
    let compatible = unsafe {
        patch::stock(base.wrapping_add(STORY_VIEW_SITE)) == STORY_VIEW_STOCK
            && patch::stock(base.wrapping_add(STORY_WRITE_SITE)) == STORY_WRITE_STOCK
            && (base.wrapping_add(FILE_VTABLE + 0x10) as *const usize).read() == base.wrapping_add(0x381_e1c0)
    };
    ZERO_COPY.store(compatible, Ordering::Release);
    let reserved = {
        let mut state = WORK.state.lock().unwrap_or_else(PoisonError::into_inner);
        state.buf.try_reserve(OSI_INITIAL_CAP).is_ok()
    };
    let spawn = || {
        std::thread::Builder::new()
            .name("FasterSaving-osiris".into())
            .spawn(osiris_worker_loop)
            .is_ok()
    };
    // Without a worker, each snapshot saves the story itself.
    if !reserved || !WORK.open(spawn) {
        log::line(format_args!("parallel story: worker unavailable"));
    }
}

/// The worker runs, and the story writer can borrow its bytes.
#[cfg(test)]
pub(crate) fn ready() -> bool {
    WORK.join().worker && ZERO_COPY.load(Ordering::Acquire)
}

/// Builds a compact executable stub implementing the exact non-cloning check from
/// `0x35ede6e..0x35ede9c` (chars) and `0x30c6d0e..0x30c6d39` (items).
/// On skip: sets `edi = -1` and jumps straight to `null_fs_addr`, bypassing `GetGuid`,
/// `snprintf`, `strlen`, `FixedString::Create`, and `FixedString::DecRef`.
fn build_prepass_stub(item: bool, cont: usize, null_fs: usize) -> Option<Vec<u8>> {
    let mut c: Vec<u8> = Vec::with_capacity(96);
    // mov eax, [tpl + 0x1c]; shr eax, 0x1d
    if item {
        c.extend_from_slice(&[0x8b, 0x43, 0x1c]);
    } else {
        c.extend_from_slice(&[0x41, 0x8b, 0x44, 0x24, 0x1c]);
    }
    c.extend_from_slice(&[0xc1, 0xe8, 0x1d]);
    // cmp al, target (bl or sil) -> je skip
    if item {
        c.extend_from_slice(&[0x40, 0x38, 0xf0]);
    } else {
        c.extend_from_slice(&[0x38, 0xd8]);
    }
    let je_skip1 = c.len();
    c.extend_from_slice(&[0x74, 0x00]);
    // cmp al, 2 -> jb skip; cmp al, 5 -> ja skip; cmp al, 4 -> je skip
    c.extend_from_slice(&[0x3c, 0x02]);
    let below_skip = c.len();
    c.extend_from_slice(&[0x72, 0x00]);
    c.extend_from_slice(&[0x3c, 0x05]);
    let above_skip = c.len();
    c.extend_from_slice(&[0x77, 0x00]);
    c.extend_from_slice(&[0x3c, 0x04]);
    let je_skip2 = c.len();
    c.extend_from_slice(&[0x74, 0x00]);
    // Types 2 and 5 can reuse the level; type 3 always needs the slow path.
    c.extend_from_slice(&[0x3c, 0x03]);
    let je_slow1 = c.len();
    c.extend_from_slice(&[0x74, 0x00]);
    if item {
        c.extend_from_slice(&[0x40, 0x80, 0xfe, 0x03]);
    } else {
        c.extend_from_slice(&[0x80, 0xfb, 0x03]);
    }
    let je_slow2 = c.len();
    c.extend_from_slice(&[0x74, 0x00]);
    if item {
        c.extend_from_slice(&[0x41, 0x8b, 0x07]); // mov eax, [r15]
    } else {
        c.extend_from_slice(&[0x8b, 0x06]); // mov eax, [rsi]
    }
    if item {
        c.extend_from_slice(&[0x39, 0x43, 0x40]); // cmp [rbx+0x40], eax
    } else {
        c.extend_from_slice(&[0x41, 0x39, 0x44, 0x24, 0x40]); // cmp [r12+0x40], eax
    }
    let je_skip3 = c.len();
    c.extend_from_slice(&[0x74, 0x00]);

    // Replay only the loads. The original call keeps its return address, unwind info and shadow space.
    let slow_pos = c.len();
    c.extend_from_slice(&[0x48, 0x8b, 0x51, 0x20, 0x48, 0x8b, 0x49, 0x28]);
    c.extend_from_slice(&patch::ABS_JUMP);
    c.extend_from_slice(&cont.to_le_bytes());

    // skip path: jmp [rip+0]; null_fs (`mov edi, -1` already lives at `null_fs`)
    let skip_pos = c.len();
    c.extend_from_slice(&patch::ABS_JUMP);
    c.extend_from_slice(&null_fs.to_le_bytes());

    for pos in [je_skip1, below_skip, above_skip, je_skip2, je_skip3] {
        let disp = u8::try_from(skip_pos.checked_sub(pos.checked_add(2)?)?).ok()?;
        *c.get_mut(pos.checked_add(1)?)? = disp;
    }
    for pos in [je_slow1, je_slow2] {
        let disp = u8::try_from(slow_pos.checked_sub(pos.checked_add(2)?)?).ok()?;
        *c.get_mut(pos.checked_add(1)?)? = disp;
    }

    Some(c)
}

fn install_fast_prepass(plan: &mut Plan, base: usize) {
    for (label, site, stock, item, null_fs) in [
        (
            "char",
            CHAR_PREPASS_SKIP_SITE,
            CHAR_PREPASS_STOCK.as_slice(),
            false,
            CHAR_PREPASS_NULL_FS,
        ),
        (
            "item",
            ITEM_PREPASS_SKIP_SITE,
            ITEM_PREPASS_STOCK.as_slice(),
            true,
            ITEM_PREPASS_NULL_FS,
        ),
    ] {
        let at = base.wrapping_add(site);
        // SAFETY: check all 13 bytes, including the call we leave in place.
        if unsafe { core::slice::from_raw_parts(at as *const u8, stock.len()) } != stock {
            log::line(format_args!("fast prepass: {label} stock mismatch"));
            continue;
        }
        let stub = build_prepass_stub(item, at.wrapping_add(8), base.wrapping_add(null_fs))
            .ok_or(patch::Error::OutOfRange(at))
            .and_then(|code| patch::executable(at, &code));
        let result = stub.and_then(|stub| {
            // SAFETY: a jump preserves the caller's aligned stack and existing shadow space.
            unsafe { plan.sequence(at, stock.get(..8).unwrap_or_default(), stub, JUMP) }
        });
        plan.check(&format!("fast prepass: {label}"), result);
    }
}

unsafe extern "system" fn state1_emit_hook(system: *mut u8, event: *mut u8) {
    STATE_ADVANCED.set(true);
    let addr = GAME.load(Ordering::Acquire).wrapping_add(STATE1_EMIT_SITE.1);
    // SAFETY: verified `bg3_dx11.exe!0x2b2c510`.
    let orig = unsafe { function!(addr => State1EmitFn) };
    // SAFETY: forwarding caller's exact arguments.
    unsafe { orig(system, event) };
}

unsafe extern "system" fn snapshot_hook(mgr: *mut u8, context: *mut u8, request: *mut u8) {
    let base = GAME.load(Ordering::Acquire);
    // SAFETY: request is the active save descriptor, owned by this invocation.
    let parallel = unsafe { kick_osiris_snapshot(base, request) };
    let previous = OWNS_SNAPSHOT.replace(parallel);
    // SAFETY: only requests with a descriptor take 2b26b72 -> 2b26cb6 and enter state 3.
    if !request.is_null() && unsafe { request.cast::<usize>().read_unaligned() } != 0 {
        STATE_ADVANCED.set(true);
    }
    let addr = base.wrapping_add(SNAPSHOT_SITE.1);
    // SAFETY: verified `bg3_dx11.exe!0x2b27cc0`.
    let orig = unsafe { function!(addr => SnapshotFn) };
    // SAFETY: forwarding caller's exact arguments.
    unsafe { orig(mgr, context, request) };
    OWNS_SNAPSHOT.set(previous);
    if parallel {
        WORK.release();
    }
}

/// Only the file helper reads this non-owning view. Neither of the owning descriptors is changed.
#[repr(C)]
struct FileOutput {
    vtable: usize,
    path: core::mem::MaybeUninit<[u8; 0x18]>,
    storage: core::mem::MaybeUninit<[u8; 0x38]>,
    data: *const u8,
    available: usize,
    offset: usize,
    len: usize,
}

const _: () = {
    assert!(size_of::<FileOutput>() == 0x78 && align_of::<FileOutput>() == 8);
    assert!(core::mem::offset_of!(FileOutput, data) == 0x58);
    assert!(core::mem::offset_of!(FileOutput, offset) == 0x68);
    assert!(core::mem::offset_of!(FileOutput, len) == 0x70);
    assert!(size_of::<OsiSmartBuf>() == 0x60 && align_of::<OsiSmartBuf>() == 8);
    assert!(size_of::<VecOsiFile>() == 40);
    assert!(core::mem::offset_of!(VecOsiFile, vtable) == 0 && align_of::<VecOsiFile>() == 8);
    assert!(size_of::<OsiFileVtable>() == 0x20 && align_of::<OsiFileVtable>() == 8);
    assert!(core::mem::offset_of!(OsiFileVtable, write) == 0x10);
};

impl FileOutput {
    fn borrow_story(&mut self, bytes: StoryBytes) -> bool {
        if !self.data.is_null() || self.available != 0 || self.offset != 0 || self.len != 0 {
            return false;
        }
        self.data = bytes.data;
        self.available = bytes.len;
        self.len = bytes.len;
        true
    }
}

unsafe extern "system" fn osiris_save_hook(osiris_ptr: *mut u8, smart: *mut OsiSmartBuf, a: u8, b: u8) -> u8 {
    type WriteFn = unsafe extern "system" fn(*mut u8, *const u8, usize) -> usize;
    if let Some(bytes) = STORY_BYTES.take()
        && bytes.osiris == osiris_ptr as usize
        && a == 0
        && b == 0
        && !smart.is_null()
    {
        let raw = smart.cast::<u8>();
        // SAFETY: 33d14 queues exactly one header byte; the worker bytes already include it.
        let (head, cursor, file) = unsafe {
            (
                raw.add(8).cast::<*mut u8>().read_unaligned(),
                raw.add(0x10).cast::<*mut u8>().read_unaligned(),
                raw.add(0x40).cast::<*mut FileOutput>().read_unaligned(),
            )
        };
        if !file.is_null() && !head.is_null() && cursor == head.wrapping_add(1) {
            // SAFETY: both pinned smart-buffer adapters start with a vtable pointer.
            let vt = unsafe { file.cast::<usize>().read() };
            let base = GAME.load(Ordering::Acquire);
            let is_file = vt == base.wrapping_add(FILE_VTABLE);
            if is_file || vt == base.wrapping_add(INLINE_VTABLE) {
                // SAFETY: only 38210d0 constructs FileOutput. Its destructor frees +0x28/+0x40, not the view.
                let borrowed =
                    is_file && ZERO_COPY.load(Ordering::Acquire) && unsafe { &mut *file }.borrow_story(bytes);
                // SAFETY: prevent the destructor from writing the constructor byte after the complete stream.
                unsafe { raw.add(0x10).cast::<*mut u8>().write_unaligned(head) };
                if borrowed {
                    return 1;
                }
                // SAFETY: both pinned adapters have Write at slot 2. Never retry after a partial write.
                let written = unsafe {
                    let write: WriteFn = (vt.wrapping_add(0x10) as *const WriteFn).read();
                    write(file.cast(), bytes.data, bytes.len)
                };
                return u8::from(written == bytes.len);
            }
        }
    }
    // SAFETY: fall back before modifying the adapter, via the original import slot.
    unsafe {
        let slot = GAME.load(Ordering::Acquire).wrapping_add(OSIRIS_SAVE_IAT);
        let save = (slot as *const OsirisSaveFn).read();
        save(osiris_ptr, smart, a, b)
    }
}

unsafe extern "system" fn save_update_hook(system: *mut u8, ctx: *mut u8) {
    let addr = GAME.load(Ordering::Acquire).wrapping_add(SAVE_UPDATE_SITE.1);
    // SAFETY: verified `bg3_dx11.exe!0x2b26630`.
    let orig = unsafe { function!(addr => SaveUpdateFn) };
    let previous = STATE_ADVANCED.get();
    for _ in 0..3 {
        STATE_ADVANCED.set(false);
        // SAFETY: forwarding caller's exact arguments; re-runs only if state just advanced.
        unsafe { orig(system, ctx) };
        if !STATE_ADVANCED.get() {
            break;
        }
    }
    STATE_ADVANCED.set(previous);
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::ptr;

    // Set the nonvolatile registers as they are at each patched instruction.
    #[unsafe(naked)]
    unsafe extern "system" fn probe(
        stub: usize,
        template: *const u64,
        target: usize,
        level: *const u32,
        item: u8,
    ) -> usize {
        core::arch::naked_asm!(
            "mov r10, rcx",
            "mov rcx, rdx",
            "cmp byte ptr [rsp+0x28], 0",
            "push rbx",
            "push rsi",
            "push r12",
            "push r15",
            "mov r12, rdx",
            "mov r15, r9",
            "mov rbx, r8",
            "mov rsi, r9",
            "cmovne rbx, rdx",
            "cmovne rsi, r8",
            "sub rsp, 0x28",
            "call r10",
            "add rsp, 0x28",
            "pop r15",
            "pop r12",
            "pop rsi",
            "pop rbx",
            "ret"
        );
    }

    extern "system" fn slow(world: usize, handle: usize) -> usize {
        if (world, handle) == (0x1234, 0x5678) { 1 } else { 2 }
    }

    extern "system" fn skip() -> usize {
        0
    }

    #[test]
    fn prepass_matches_both_native_clone_predicates_and_replays_guid_arguments() {
        for item in [false, true] {
            let code = build_prepass_stub(item, slow as *const () as usize, skip as *const () as usize).expect("stub");
            let stub = patch::executable(slow as *const () as usize, &code).expect("page");
            for kind in 0_u64..8 {
                for target in 0_usize..8 {
                    for level in [7_u32, 8] {
                        let template = [0_u64, 0, 0, kind << 61, 0x5678, 0x1234, 0, 0, 7];
                        let clone = kind != target as u64
                            && matches!(kind, 2 | 3 | 5)
                            && (kind == 3 || target == 3 || level != 7);
                        // SAFETY: probe keeps both inputs live and saves all modified nonvolatile registers.
                        let result =
                            unsafe { probe(stub, template.as_ptr(), target, &raw const level, u8::from(item)) };
                        assert_eq!(result, usize::from(clone), "{item} {kind} {target} {level}");
                    }
                }
            }
        }
    }

    #[test]
    fn story_writer_borrows_only_the_empty_view_and_consumes_the_pending_header() {
        let mut header = 0_u8;
        let head = &raw mut header;
        let mut file = FileOutput {
            vtable: GAME.load(Ordering::Acquire).wrapping_add(FILE_VTABLE),
            path: core::mem::MaybeUninit::uninit(),
            storage: core::mem::MaybeUninit::new([0x5a; 0x38]),
            data: ptr::null(),
            available: 0,
            offset: 0,
            len: 0,
        };
        let mut smart = OsiSmartBuf { raw: [0; 0x60] };
        let smart = &raw mut smart;
        let raw = smart.cast::<u8>();
        let data = [0, 1, 2, 3];
        let bytes = StoryBytes {
            osiris: 123,
            data: data.as_ptr(),
            len: data.len(),
        };
        STORY_BYTES.set(Some(bytes));
        ZERO_COPY.store(true, Ordering::Release);
        // SAFETY: initialize the same slots as the constructor. No native call is needed on a hit.
        unsafe {
            raw.add(8).cast::<*mut u8>().write_unaligned(head);
            raw.add(0x10).cast::<*mut u8>().write_unaligned(head.add(1));
            raw.add(0x40).cast::<*mut FileOutput>().write_unaligned(&raw mut file);
            assert_eq!(osiris_save_hook(bytes.osiris as *mut u8, smart, 0, 0), 1);
            assert_eq!(raw.add(0x10).cast::<*mut u8>().read_unaligned(), head);
            assert_eq!(file.storage.assume_init(), [0x5a; 0x38]);
        }
        assert!(STORY_BYTES.get().is_none());
        assert_eq!((file.data, file.offset, file.len), (data.as_ptr(), 0, data.len()));
        assert!(!file.borrow_story(bytes));
        ZERO_COPY.store(false, Ordering::Release);
    }
}
