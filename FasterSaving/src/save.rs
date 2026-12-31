//! Save compression for `bg3_dx11.exe` 4.78.54.485.
//!
//! 1. Inner `.lsf` sections use LZ4 fast (`0x12`) instead of LZ4-HC level 5 (`0x22`), and `values` is stored raw.
//! 2. The package call at `0x413f71f` compresses with multithreaded `libzstd`.
//! 3. The package MD5 is computed while its entries compress.

use core::{
    ffi::c_void,
    ptr,
    sync::atomic::{AtomicBool, AtomicUsize, Ordering},
};
use std::{
    cell::Cell,
    path::PathBuf,
    sync::{
        Mutex, OnceLock, PoisonError,
        mpsc::{self, RecvTimeoutError},
    },
};

use crate::cache::{self, CacheKey};
use crate::config::Config;
use crate::game::{Each, call};
use crate::patch::{BytePatch, Plan};
use crate::zstd::Context;
use crate::{IDLE, function, hot, log, repack};
use md5::{Digest as _, Md5};

// Addresses in comments are those of `bg3_dx11.exe`.
pub(crate) const INNER_LZ4_SITES: Each<[usize; 3]> = Each(
    [0x2a3_c454, 0x2a3_c4e9, 0x2a3_c5bc],
    [0x2a3_c367, 0x2a3_c3fc, 0x2a3_c4cc],
);
pub(crate) const INNER_LZ4_STOCK: [u8; 4] = [0x45, 0x8d, 0x41, 0x22]; // lea r8d, [r9 + 0x22]
const INNER_LZ4_FAST: [u8; 4] = [0x45, 0x8d, 0x41, 0x12]; // lea r8d, [r9 + 0x12]

pub(crate) const LSPK_COMPRESS_CALL: Each<usize> = Each(0x413_f71f, 0x417_5caf);
pub(crate) const COMPRESS_BUFFER_FN: Each<usize> = Each(0x412_c920, 0x416_2eb0);

pub(crate) const PACKAGE_MD5_CALL: Each<usize> = Each(0x0ff_dab0, 0xff_eb20);
pub(crate) const PACKAGE_MD5_FN: Each<usize> = Each(0x3c9_8020, 0x3c9_8870);

pub(crate) const VALUES_LZ4F_CALL: Each<usize> = Each(0x40f_dca1, 0x413_40e1);
pub(crate) const LZ4F_UPDATE_FN: Each<usize> = Each(0x412_c450, 0x416_29e0);
const GET_TLS_BUF_FN: Each<usize> = Each(0x412_d140, 0x416_36d0);
const ENSURE_BUF_CAP_FN: Each<usize> = Each(0x412_ce80, 0x416_3410);

const ATTR_GROW_FN: Each<usize> = Each(0x410_4d90, 0x413_b1d0);
const NODE_GROW_FN: Each<usize> = Each(0x410_4ed0, 0x413_b310);
const KEY_GROW_FN: Each<usize> = Each(0x410_5010, 0x413_b450);
const NAME_FN: Each<usize> = Each(0x410_4740, 0x413_ab80);
const REQUEST_FN: Each<usize> = Each(0x2a3_93c0, 0x2a3_92d0);
const JOB_FN: Each<usize> = Each(0x2a3_c1e0, 0x2a3_c0f0);
const TRANSFER_FN: Each<usize> = Each(0x40e_65f0, 0x411_cba0);
const ADD_FILE_FN: Each<usize> = Each(0x414_0000, 0x417_6590);

pub(crate) const GROW_SITES: [Each<(usize, usize)>; 4] = [
    call(0x40f_ba32, 0x413_1e72, ATTR_GROW_FN),
    call(0x40f_f96b, 0x413_5dab, NODE_GROW_FN),
    call(0x40f_fc98, 0x413_60d8, NODE_GROW_FN),
    call(0x40f_fd0b, 0x413_614b, KEY_GROW_FN),
];
pub(crate) const NAME_SITE: Each<(usize, usize)> = call(0x40f_b9d9, 0x413_1e19, NAME_FN);
pub(crate) const REQUEST_SITE: Each<(usize, usize)> = call(0x426_692c, 0x429_d19c, REQUEST_FN);
pub(crate) const JOB_SITE: Each<(usize, usize)> = call(0x2a3_d1c9, 0x2a3_d0d9, JOB_FN);
pub(crate) const TRANSFER_SITE: Each<(usize, usize)> = call(0x2a3_cce6, 0x2a3_cbf6, TRANSFER_FN);
pub(crate) const ADD_FILE_SITE: Each<(usize, usize)> = call(0x2a3_c7e3, 0x2a3_c6f3, ADD_FILE_FN);

/// Skip our Zstd context for small files (`meta.lsf`, `SaveInfo.json`, etc.) where stock is already instant.
const MIN_MT_BYTES: usize = 32 * 1024;
/// Only spawn multiple threads for entries large enough to benefit.
const MIN_MULTI_WORKER_BYTES: usize = if cfg!(miri) { 4096 } else { 1024 * 1024 };

type CompressFn = unsafe extern "system" fn(*const u8, usize, *mut u8, *mut usize, u32) -> u8;
type PackageMd5Fn = unsafe extern "system" fn(*const PackageFileList, *mut u8);
type Lz4fUpdateFn = unsafe extern "system" fn(*mut c_void, *const u8, usize, *mut usize) -> u8;
type GetTlsBufFn = unsafe extern "system" fn() -> *mut TlsBuf;
type EnsureBufCapFn = unsafe extern "system" fn(*mut TlsBuf, usize) -> u8;
type GrowFn = unsafe extern "system" fn(*mut u8, usize);

#[repr(C)]
struct PackageFileList {
    ptr: *const u8,
    cap: u32,
    count: u32,
}

#[repr(C)]
struct TlsBuf {
    ptr: *mut u8,
    cap: usize,
}

const _: () = {
    assert!(size_of::<PackageFileList>() == 16 && align_of::<PackageFileList>() == 8);
    assert!(core::mem::offset_of!(PackageFileList, count) == 12);
    assert!(size_of::<TlsBuf>() == 16 && align_of::<TlsBuf>() == 8);
    assert!(core::mem::offset_of!(TlsBuf, cap) == 8);
};

static GAME: AtomicUsize = AtomicUsize::new(0);
static ACTIVE_CFG: OnceLock<Config> = OnceLock::new();
static SINGLE: Mutex<Option<Context>> = Mutex::new(None);
static MULTI: Mutex<Option<Context>> = Mutex::new(None);

/// Plans the save-time patches in `bg3_dx11.exe` at `base`.
pub(crate) fn install(plan: &mut Plan, base: usize, cfg: Config) {
    GAME.store(base, Ordering::Release);
    let _ = ACTIVE_CFG.set(cfg);
    let patches = INNER_LZ4_SITES.get().map(|site| BytePatch {
        at: base.wrapping_add(site),
        expected: &INNER_LZ4_STOCK,
        replacement: &INNER_LZ4_FAST,
    });
    // SAFETY: PE build guard verified `bg3_dx11.exe` 4.78.54.485; the plan verifies stock bytes.
    let result = unsafe { plan.bytes(&patches) };
    plan.check("inner lz4", result);

    let mut redirect = |(site, target), hook: *const (), label: &str| {
        // SAFETY: the host PE was verified, and the plan checks the original call target.
        let result = unsafe { plan.calls(base, &[(site, target, hook)], None) };
        plan.check(label, result)
    };
    let job = redirect(JOB_SITE.get(), job_hook as *const (), "save job");
    if cfg.repack && job && redirect(REQUEST_SITE.get(), request_hook as *const (), "save request") {
        redirect(TRANSFER_SITE.get(), transfer_hook as *const (), "save transfer");
    }
    let pack = redirect(
        (LSPK_COMPRESS_CALL.get(), COMPRESS_BUFFER_FN.get()),
        compress_hook as *const (),
        "zstd",
    );
    let pipeline = job
        && pack
        && redirect(ADD_FILE_SITE.get(), add_file_hook as *const (), "save entry")
        && redirect(
            (PACKAGE_MD5_CALL.get(), PACKAGE_MD5_FN.get()),
            package_md5_hook as *const (),
            "package md5",
        );
    PIPELINE.store(pipeline, Ordering::Release);
    redirect(NAME_SITE.get(), name_hook as *const (), "names");
    let hooks = [grow_hook::<0>, grow_hook::<1>, grow_hook::<2>, grow_hook::<3>];
    for (site, hook) in GROW_SITES.into_iter().zip(hooks) {
        redirect(site.get(), hook as *const (), "array growth");
    }
    redirect(
        (VALUES_LZ4F_CALL.get(), LZ4F_UPDATE_FN.get()),
        values_raw_lz4f_hook as *const (),
        "raw values",
    );
}

/// Emits a valid uncompressed LZ4 frame block (`0x8000_0000 | len`) for LSF `values` sections.
/// BG3's `0x412c2e0` always sets `contentChecksumFlag = 0` and `autoFlush = 1`, so bypassing `LZ4F_compressUpdate`
/// preserves exact frame framing and endmark validity.
unsafe extern "system" fn values_raw_lz4f_hook(
    ctx: *mut c_void,
    src: *const u8,
    src_len: usize,
    out_len: *mut usize,
) -> u8 {
    let base = GAME.load(Ordering::Acquire);
    let orig_addr = base.wrapping_add(LZ4F_UPDATE_FN.get());
    let get_tls = base.wrapping_add(GET_TLS_BUF_FN.get());
    let ensure_cap = base.wrapping_add(ENSURE_BUF_CAP_FN.get());
    let fallback = || {
        // SAFETY: `orig_addr` is verified `bg3_dx11.exe!0x412c450` with the exact Win64 ABI.
        let func = unsafe { function!(orig_addr => Lz4fUpdateFn) };
        // SAFETY: forwarding caller's original arguments unmodified.
        unsafe { func(ctx, src, src_len, out_len) }
    };
    if src.is_null() || out_len.is_null() || src_len == 0 || src_len > 0x10000 {
        return fallback();
    }
    let Ok(block_len) = u32::try_from(src_len) else {
        return fallback();
    };
    let need = src_len.saturating_add(4);
    // SAFETY: `get_tls` is verified `0x412d140`, returning this thread's scratch `TlsBuf`.
    let tls_fn = unsafe { function!(get_tls => GetTlsBufFn) };
    // SAFETY: calling game helper with no args.
    let tls = unsafe { tls_fn() };
    if tls.is_null() {
        return fallback();
    }
    // SAFETY: `ensure_cap` is verified `0x412ce80`.
    let ensure_fn = unsafe { function!(ensure_cap => EnsureBufCapFn) };
    // SAFETY: `tls` is non-null and valid for the duration of the call.
    if unsafe { ensure_fn(tls, need) } == 0 {
        return fallback();
    }
    // SAFETY: `ensure_fn` succeeded, so `(*tls).ptr` is writable for at least `need` bytes.
    let dst = unsafe { (*tls).ptr };
    if dst.is_null() {
        return fallback();
    }
    let hdr = (0x8000_0000_u32 | block_len).to_le_bytes();
    // SAFETY: `dst[..4]`, `dst[4..4+src_len]`, `src[..src_len]`, and `out_len` are valid non-overlapping buffers.
    unsafe {
        ptr::copy_nonoverlapping(hdr.as_ptr(), dst, 4);
        ptr::copy_nonoverlapping(src, dst.add(4), src_len);
        *out_len = need;
    }
    1
}

/// All four stock call sites request at least capacity + 0x4000.
/// `SITE` is the call in `GROW_SITES` that it replaces.
unsafe extern "system" fn grow_hook<const SITE: usize>(vec: *mut u8, requested: usize) {
    #[expect(clippy::indexing_slicing, reason = "checked when it compiles")]
    let (_, target) = const { GROW_SITES[SITE] }.get();
    let addr = GAME.load(Ordering::Acquire).wrapping_add(target);
    // SAFETY: stock reads capacity at +8 and accepts usize in RDX for all three array types.
    unsafe {
        let grow = function!(addr => GrowFn);
        let cap = vec.add(8).cast::<u32>().read_unaligned();
        let doubled = cap.checked_mul(2).unwrap_or(cap);
        grow(vec, requested.max(doubled as usize));
    }
}

thread_local! {
    static NAMES: [Cell<u64>;4096] = const { [const { Cell::new(u64::MAX) };4096] };
}

/// Cache only integer hints. Revalidate against the current table even when a serializer address is reused.
unsafe extern "system" fn name_hook(table: *const u8, name: *const u32) -> u32 {
    type Intern = unsafe extern "system" fn(*const u8, *const u32) -> u32;
    if table.is_null() || name.is_null() {
        return u32::MAX;
    }
    // SAFETY: 41048a5 reads this FixedString ID; 4104882..41048fa encodes bucket:index.
    let id = unsafe { name.read_unaligned() };
    let slot = (id ^ (id >> 16)) as usize & 4095;
    let cached = NAMES.with(|cache| cache.get(slot).map_or(u64::MAX, Cell::get));
    if cached >> 32 == u64::from(id) {
        let hint = u32::try_from(cached & 0xffff_ffff).unwrap_or(u32::MAX);
        // SAFETY: 4104702 stores the bucket count at table+8, 4104898 reads the row size at +12.
        if unsafe { name_matches(table, hint, id) } {
            return hint;
        }
    }
    // SAFETY: the original call site provides the table and FixedString pointers.
    unsafe {
        let intern = function!(GAME.load(Ordering::Acquire).wrapping_add(NAME_FN.get()) => Intern);
        let result = intern(table, name);
        NAMES.with(|cache| {
            if let Some(cell) = cache.get(slot) {
                cell.set((u64::from(id) << 32) | u64::from(result));
            }
        });
        result
    }
}

unsafe fn name_matches(table: *const u8, hint: u32, id: u32) -> bool {
    let bucket = (hint >> 16) as usize;
    let index = (hint & 0xffff) as usize;
    // SAFETY: the writer owns the table. Bound both indices before reading the live bucket and ID.
    unsafe {
        let buckets = table.cast::<*const u8>().read_unaligned();
        if buckets.is_null() || bucket >= table.add(8).cast::<u32>().read_unaligned() as usize {
            return false;
        }
        let row = buckets.add(bucket << 4);
        if index >= row.add(12).cast::<u16>().read_unaligned() as usize {
            return false;
        }
        let ids = row.cast::<*const u32>().read_unaligned();
        !ids.is_null() && ids.add(index).read_unaligned() == id
    }
}

fn call_original(src: *const u8, src_len: usize, dst: *mut u8, dst_len: *mut usize, flags: u32) -> u8 {
    let orig = GAME.load(Ordering::Acquire).wrapping_add(COMPRESS_BUFFER_FN.get());
    // SAFETY: `orig` is the verified address of `bg3_dx11.exe!0x412c920` with the exact Win64 ABI.
    let func = unsafe { function!(orig => CompressFn) };
    // SAFETY: forwarding the caller's original arguments unmodified.
    unsafe { func(src, src_len, dst, dst_len, flags) }
}

/// Small entries share one single-threaded context and large ones a multithreaded context.
fn compress_zstd(src: &[u8], dst: &mut [u8], level: i32) -> Option<usize> {
    let (pool, workers) = if src.len() >= MIN_MULTI_WORKER_BYTES {
        let cpus = std::thread::available_parallelism().map_or(4, std::num::NonZero::get);
        (&MULTI, i32::try_from(cpus.min(12)).unwrap_or(4))
    } else {
        (&SINGLE, 0)
    };
    let mut guard = pool.lock().unwrap_or_else(PoisonError::into_inner);
    if guard.is_none() {
        *guard = Context::new(level, workers);
    }
    guard.as_mut()?.compress(src, dst)
}

type Digest = (u32, u64, [u8; 16]);
enum Md5Cmd {
    Reset(u64),
    Chunk(u64, Vec<u8>),
    Borrowed {
        generation: u64,
        address: usize,
        len: usize,
        done: mpsc::Sender<()>,
    },
    Finalize(u64, mpsc::Sender<Digest>),
}

static PIPELINE: AtomicBool = AtomicBool::new(false);
static MD5_TX: OnceLock<Option<mpsc::Sender<Md5Cmd>>> = OnceLock::new();

#[derive(Clone, Copy, Default)]
struct Job {
    generation: u64,
    bytes: u64,
    count: u32,
    in_entry: bool,
    md5_valid: bool,
}

thread_local! {
    static JOB: Cell<Option<Job>> = const { Cell::new(None) };
}

fn md5_worker(rx: &mpsc::Receiver<Md5Cmd>) {
    let mut active = None;
    let mut hasher = Md5::new();
    let mut count = 0_u32;
    let mut size = 0_u64;
    loop {
        let cmd = match rx.recv_timeout(IDLE) {
            Ok(cmd) => cmd,
            // A save that still sends chunks gets no digest and hashes the files instead.
            Err(RecvTimeoutError::Timeout) if hot::retired() => return,
            Err(RecvTimeoutError::Timeout) => continue,
            Err(RecvTimeoutError::Disconnected) => return,
        };
        match cmd {
            Md5Cmd::Reset(id) => {
                active = Some(id);
                hasher.reset();
                count = 0;
                size = 0;
            }
            Md5Cmd::Chunk(id, bytes) if active == Some(id) => {
                hasher.update(&bytes);
                count = count.saturating_add(1);
                size = size.saturating_add(bytes.len() as u64);
            }
            Md5Cmd::Borrowed {
                generation,
                address,
                len,
                done,
            } if active == Some(generation) => {
                // SAFETY: pipe_md5_feed holds the input alive until this worker acknowledges its last read.
                let bytes = unsafe { core::slice::from_raw_parts(core::ptr::with_exposed_provenance(address), len) };
                hasher.update(bytes);
                count = count.saturating_add(1);
                size = size.saturating_add(bytes.len() as u64);
                let _ = done.send(());
            }
            Md5Cmd::Finalize(id, reply) if active == Some(id) => {
                active = None;
                let _ = reply.send((count, size, hasher.finalize_reset().into()));
            }
            _ => {}
        }
    }
}

fn md5_tx() -> Option<&'static mpsc::Sender<Md5Cmd>> {
    MD5_TX
        .get_or_init(|| {
            let (tx, rx) = mpsc::channel();
            std::thread::Builder::new()
                .name("FasterSaving-md5".to_owned())
                .spawn(move || md5_worker(&rx))
                .ok()?;
            Some(tx)
        })
        .as_ref()
}

unsafe extern "system" fn request_hook(
    manager: *mut u8,
    result: *mut u8,
    name: *const u8,
    mode: u8,
    flags: u32,
) -> *mut u8 {
    type Request = unsafe extern "system" fn(*mut u8, *mut u8, *const u8, u8, u32) -> *mut u8;
    repack::cancel();
    // SAFETY: 426692c passes a hidden result pointer and a fifth stack argument to the request queue.
    unsafe {
        let request = function!(GAME.load(Ordering::Acquire).wrapping_add(REQUEST_FN.get()) => Request);
        request(manager, result, name, mode, flags)
    }
}

unsafe extern "system" fn job_hook(job: *mut u8) {
    type Run = unsafe extern "system" fn(*mut u8);
    let generation = repack::cancel();
    if PIPELINE.load(Ordering::Acquire)
        && let Some(tx) = md5_tx()
    {
        let _ = tx.send(Md5Cmd::Reset(generation));
    }
    JOB.set(Some(Job {
        generation,
        md5_valid: PIPELINE.load(Ordering::Acquire),
        ..Job::default()
    }));
    // SAFETY: 2a3d1c9 invokes the save job with RCX only and discards the result.
    unsafe {
        let run = function!(GAME.load(Ordering::Acquire).wrapping_add(JOB_FN.get()) => Run);
        run(job);
    }
    JOB.set(None);
}

/// The destination directory and final .lsv are adjacent strings in the job's save descriptor.
unsafe fn final_path(dir: *const u8) -> Option<PathBuf> {
    if dir.is_null() {
        return None;
    }
    // SAFETY: ffe796/ffe80a construct the two 24-byte strings; 2a3ccda passes the first.
    let path = unsafe { dir.add(0x18) };
    // SAFETY: 40ea7d0 reads length and capacity at +16/+20, with inline storage below 16.
    let (len, cap) = unsafe {
        (
            path.add(16).cast::<u32>().read_unaligned(),
            path.add(20).cast::<u32>().read_unaligned(),
        )
    };
    if len > cap || !(5..=131_072).contains(&len) {
        return None;
    }
    // SAFETY: the descriptor is still alive and owns len bytes until job cleanup.
    let bytes = unsafe {
        let data = if cap < 16 {
            path
        } else {
            path.cast::<*const u8>().read_unaligned()
        };
        if data.is_null() {
            return None;
        }
        core::slice::from_raw_parts(data, len as usize)
    };
    let path = PathBuf::from(core::str::from_utf8(bytes).ok()?);
    (path.is_absolute() && path.extension()?.eq_ignore_ascii_case("lsv")).then_some(path)
}

unsafe extern "system" fn transfer_hook(
    src: *const u8,
    dir: *const u8,
    pattern: *const u8,
    recurse: u8,
    options: *const u8,
) -> u8 {
    type Transfer = unsafe extern "system" fn(*const u8, *const u8, *const u8, u8, *const u8) -> u8;
    // SAFETY: 2a3cce6 passes five arguments after the archive destructor at 2a3cb01.
    let ok = unsafe {
        let transfer = function!(GAME.load(Ordering::Acquire).wrapping_add(TRANSFER_FN.get()) => Transfer);
        transfer(src, dir, pattern, recurse, options)
    };
    if ok != 0
        && let Some(job) = JOB.get()
        && let Some(&cfg) = ACTIVE_CFG.get()
    {
        // SAFETY: the caller retains its descriptor across the transfer.
        if let Some(path) = unsafe { final_path(dir) } {
            // An address inside the redirected call that runs this hook.
            let hooked = GAME
                .load(Ordering::Acquire)
                .wrapping_add(TRANSFER_SITE.get().0)
                .wrapping_add(1);
            repack::schedule(path, job.generation, cfg.repack_level, hooked);
        } else {
            log::line(format_args!("repack: skipped (invalid save path)"));
        }
    }
    ok
}

unsafe extern "system" fn add_file_hook(writer: *mut u8, name: *const u8, path: *const u8, flags: u32) -> u8 {
    type Add = unsafe extern "system" fn(*mut u8, *const u8, *const u8, u32) -> u8;
    let before = JOB.get();
    if let Some(mut job) = before {
        // 413f682 can bypass compression on a nonempty solid archive regardless of entry flags.
        // SAFETY: the package writer is live throughout the stock call.
        job.md5_valid &= flags == 0x23 && !writer.is_null() && unsafe { writer.add(0x2e).read() & 4 == 0 };
        job.in_entry = true;
        JOB.set(Some(job));
    }
    // SAFETY: the save-specific file loop at 2a3c7e3 passes three pointers and a flags word.
    let ok = unsafe {
        let add = function!(GAME.load(Ordering::Acquire).wrapping_add(ADD_FILE_FN.get()) => Add);
        add(writer, name, path, flags)
    };
    if let (Some(prev), Some(mut job)) = (before, JOB.get()) {
        job.md5_valid &= ok != 0;
        JOB.set(Some(job));
        // With solid mode off and flags 0x23, only the zero-length branch at 413f89f skips the compressor.
        if job.md5_valid && job.count == prev.count {
            pipe_md5_feed(&[], || ());
            job = JOB.get().unwrap_or(job);
        }
        job.in_entry = false;
        JOB.set(Some(job));
    }
    ok
}

// A scoped wait covers every return and unwind. A discarded stale command drops its sender.
struct WaitForRead(mpsc::Receiver<()>);
impl Drop for WaitForRead {
    fn drop(&mut self) {
        let _ = self.0.recv();
    }
}

fn pipe_md5_feed<T>(src: &[u8], encode: impl FnOnce() -> T) -> T {
    let Some(mut job) = JOB.get().filter(|job| job.in_entry && job.md5_valid) else {
        return encode();
    };
    let Some(Some(tx)) = MD5_TX.get() else {
        return encode();
    };
    job.count = job.count.saturating_add(1);
    job.bytes = job.bytes.saturating_add(src.len() as u64);
    JOB.set(Some(job));
    if src.len() < MIN_MULTI_WORKER_BYTES {
        let _ = tx.send(Md5Cmd::Chunk(job.generation, src.to_vec()));
        return encode();
    }

    let (done, rx) = mpsc::channel();
    let command = Md5Cmd::Borrowed {
        generation: job.generation,
        address: src.as_ptr().expose_provenance(),
        len: src.len(),
        done,
    };
    if tx.send(command).is_err() {
        return encode();
    }
    let _wait = WaitForRead(rx);
    encode()
}

fn pipeline_digest(job: Job, count: u32) -> Option<[u8; 16]> {
    if !job.md5_valid || job.count != count || job.in_entry {
        return None;
    }
    let (reply, rx) = mpsc::channel();
    MD5_TX
        .get()?
        .as_ref()?
        .send(Md5Cmd::Finalize(job.generation, reply))
        .ok()?;
    let (entries, bytes, digest) = rx.recv().ok()?;
    (entries == count && bytes == job.bytes).then_some(digest)
}

unsafe extern "system" fn package_md5_hook(list: *const PackageFileList, out: *mut u8) {
    if let Some(job) = JOB.get()
        && !list.is_null()
        && !out.is_null()
    {
        // SAFETY: 3c9804d reads count at +12; ffdab0 supplies 16 output bytes.
        if let Some(digest) = pipeline_digest(job, unsafe { (*list).count }) {
            // SAFETY: output is the caller's 16-byte digest.
            unsafe { ptr::copy_nonoverlapping(digest.as_ptr(), out, 16) };
            return;
        }
        log::line(format_args!(
            "pipeline_md5: missing or mismatched entries/bytes; hashing files"
        ));
    }
    // SAFETY: the original call target was verified before installing this hook.
    unsafe {
        let fallback = function!(GAME.load(Ordering::Acquire).wrapping_add(PACKAGE_MD5_FN.get()) => PackageMd5Fn);
        fallback(list, out);
    }
}

/// Replacement for `bg3_dx11.exe!0x412c920` called exclusively from LSPK pack site `0x413f71f`.
unsafe extern "system" fn compress_hook(
    src: *const u8,
    src_len: usize,
    dst: *mut u8,
    dst_len: *mut usize,
    flags: u32,
) -> u8 {
    let Some(&cfg) = ACTIVE_CFG.get() else {
        return call_original(src, src_len, dst, dst_len, flags);
    };
    if src.is_null() && src_len != 0 {
        if let Some(mut job) = JOB.get() {
            job.md5_valid = false;
            JOB.set(Some(job));
        }
        return call_original(src, src_len, dst, dst_len, flags);
    }
    let input = if src_len == 0 {
        &[]
    } else {
        // SAFETY: the engine owns src_len immutable bytes until this call returns.
        unsafe { core::slice::from_raw_parts(src, src_len) }
    };
    pipe_md5_feed(input, || {
        if cfg.zstd_level == 0
            || src.is_null()
            || dst.is_null()
            || dst_len.is_null()
            || (flags & 0xf) != 3
            || src_len < MIN_MT_BYTES
        {
            return call_original(src, src_len, dst, dst_len, flags);
        }
        // SAFETY: the game provides writable capacity via dst_len.
        let dst_cap = unsafe { *dst_len };
        if dst_cap == 0 {
            return call_original(src, src_len, dst, dst_len, flags);
        }
        // SAFETY: validated non-null and non-zero capacity above.
        let dst_slice = unsafe { core::slice::from_raw_parts_mut(dst, dst_cap) };

        let cache_key = CacheKey::compute(input);
        if let Some(key) = cache_key
            && let Some(frame) = cache::lookup(key, false)
            && let Some(target) = dst_slice.get_mut(..frame.len())
        {
            // SAFETY: `dst_len` is non-null and writable per ABI contract.
            unsafe { *dst_len = frame.len() };
            target.copy_from_slice(&frame);
            return 1;
        }

        if let Some(written) = compress_zstd(input, dst_slice, cfg.zstd_level) {
            if let Some(key) = cache_key
                && let Some(bytes) = dst_slice.get(..written)
            {
                cache::insert(key, bytes, false);
            }
            // SAFETY: `dst_len` is non-null and writable per ABI contract.
            unsafe { *dst_len = written };
            return 1;
        }

        log::line(format_args!(
            "zstd: fallback to game encoder (src={src_len} cap={dst_cap} flags={flags:#x})"
        ));
        call_original(src, src_len, dst, dst_len, flags)
    })
}

#[cfg(test)]
#[allow(clippy::arithmetic_side_effects, reason = "an overflow should fail the test")]
mod tests {
    use super::*;
    use mod_core::lspk;
    use zstd_sys::{ZSTD_decompress, ZSTD_getErrorName, ZSTD_isError};

    const LEVEL: i32 = 3;
    const REPACK_LEVEL: i32 = 19;

    thread_local! {
        /// What the stand-in game functions were asked to do on this thread.
        static CALLS: std::cell::RefCell<Vec<(&'static str, usize)>> = const { std::cell::RefCell::new(Vec::new()) };
    }

    fn note(name: &'static str, value: usize) {
        CALLS.with_borrow_mut(|calls| calls.push((name, value)));
    }

    fn calls() -> Vec<(&'static str, usize)> {
        CALLS.take()
    }

    /// A file of the save, and what the package got for it.
    struct Entry {
        data: Vec<u8>,
        packed: Vec<u8>,
        ok: u8,
    }

    impl Entry {
        fn new(data: Vec<u8>) -> Self {
            Self {
                data,
                packed: Vec::new(),
                ok: 1,
            }
        }

        fn unpacked(&self) -> Vec<u8> {
            if self.packed.starts_with(&[0x28, 0xb5, 0x2f, 0xfd]) {
                decompress(&self.packed, self.data.len())
            } else {
                self.packed.clone()
            }
        }
    }

    fn decompress(packed: &[u8], len: usize) -> Vec<u8> {
        let mut raw = vec![0; len];
        // SAFETY: both slices are valid for their lengths.
        let done = unsafe { ZSTD_decompress(raw.as_mut_ptr().cast(), len, packed.as_ptr().cast(), packed.len()) };
        assert_eq!(done, len);
        raw
    }

    unsafe extern "system" fn game_job(job: *mut u8) {
        // SAFETY: `save` passes its closure.
        unsafe { (*job.cast::<c_void>().cast::<&mut dyn FnMut()>())() };
    }

    unsafe extern "system" fn game_add(_: *mut u8, _: *const u8, path: *const u8, _: u32) -> u8 {
        // SAFETY: `add` passes its entry.
        let entry = unsafe { &mut *path.cast_mut().cast::<c_void>().cast::<Entry>() };
        if !entry.data.is_empty() {
            entry.packed = vec![0; entry.data.len() * 2];
            let mut len = entry.packed.len();
            let (data, packed) = (&entry.data, entry.packed.as_mut_ptr());
            // SAFETY: both buffers are valid, as in the game's package writer.
            let ok = unsafe { compress_hook(data.as_ptr(), data.len(), packed, &raw mut len, 3) };
            assert_eq!(ok, 1);
            entry.packed.truncate(len);
        }
        entry.ok
    }

    /// The game's encoder: an exact copy, or a failure if it does not fit.
    unsafe extern "system" fn game_compress(
        src: *const u8,
        len: usize,
        dst: *mut u8,
        dst_len: *mut usize,
        _: u32,
    ) -> u8 {
        note("compress", len);
        if src.is_null() || dst.is_null() || dst_len.is_null() {
            return 0;
        }
        // SAFETY: valid buffers with the given lengths.
        unsafe {
            if *dst_len < len {
                return 0;
            }
            ptr::copy_nonoverlapping(src, dst, len);
            *dst_len = len;
        }
        1
    }

    unsafe extern "system" fn game_md5(list: *const PackageFileList, out: *mut u8) {
        // SAFETY: the test passes a list and 16 bytes.
        unsafe {
            note("md5", (*list).count as usize);
            out.write_bytes(0xaa, 16);
        }
    }

    unsafe extern "system" fn game_transfer(src: *const u8, _: *const u8, _: *const u8, _: u8, _: *const u8) -> u8 {
        u8::from(!src.is_null())
    }

    unsafe extern "system" fn game_request(
        manager: *mut u8,
        _: *mut u8,
        _: *const u8,
        mode: u8,
        flags: u32,
    ) -> *mut u8 {
        note("request", flags as usize + usize::from(mode));
        manager
    }

    unsafe extern "system" fn game_intern(_: *const u8, name: *const u32) -> u32 {
        // SAFETY: the test passes a live name.
        note("intern", unsafe { *name } as usize);
        1
    }

    unsafe extern "system" fn game_grow(_: *mut u8, requested: usize) {
        note("grow", requested);
    }

    unsafe extern "system" fn game_lz4f(_: *mut c_void, _: *const u8, len: usize, _: *mut usize) -> u8 {
        note("lz4f", len);
        7
    }

    thread_local! {
        static TLS_DATA: std::cell::RefCell<Vec<u8>> = const { std::cell::RefCell::new(Vec::new()) };
        static TLS: Cell<TlsBuf> = const { Cell::new(TlsBuf { ptr: ptr::null_mut(), cap: 0 }) };
        static TLS_FAILS: Cell<bool> = const { Cell::new(false) };
    }

    unsafe extern "system" fn game_tls() -> *mut TlsBuf {
        TLS.with(Cell::as_ptr)
    }

    unsafe extern "system" fn game_ensure(tls: *mut TlsBuf, need: usize) -> u8 {
        TLS_DATA.with_borrow_mut(|data| {
            data.resize(need, 0);
            // SAFETY: this thread's buffer.
            unsafe {
                tls.write(TlsBuf {
                    ptr: data.as_mut_ptr(),
                    cap: need,
                });
            };
        });
        u8::from(!TLS_FAILS.get())
    }

    fn game() {
        static MAPPED: OnceLock<()> = OnceLock::new();
        MAPPED.get_or_init(|| {
            let base = crate::fake_game::map(
                0x65b_6000,
                &[
                    (JOB_FN.get(), game_job as *const () as usize),
                    (ADD_FILE_FN.get(), game_add as *const () as usize),
                    (COMPRESS_BUFFER_FN.get(), game_compress as *const () as usize),
                    (PACKAGE_MD5_FN.get(), game_md5 as *const () as usize),
                    (TRANSFER_FN.get(), game_transfer as *const () as usize),
                    (REQUEST_FN.get(), game_request as *const () as usize),
                    (NAME_FN.get(), game_intern as *const () as usize),
                    (ATTR_GROW_FN.get(), game_grow as *const () as usize),
                    (NODE_GROW_FN.get(), game_grow as *const () as usize),
                    (KEY_GROW_FN.get(), game_grow as *const () as usize),
                    (LZ4F_UPDATE_FN.get(), game_lz4f as *const () as usize),
                    (GET_TLS_BUF_FN.get(), game_tls as *const () as usize),
                    (ENSURE_BUF_CAP_FN.get(), game_ensure as *const () as usize),
                ],
            );
            GAME.store(base, Ordering::Release);
            PIPELINE.store(true, Ordering::Release);
            let cfg = Config {
                zstd_level: LEVEL,
                repack_level: REPACK_LEVEL,
                ..Config::default()
            };
            assert!(ACTIVE_CFG.set(cfg).is_ok());
        });
    }

    fn save(mut job: impl FnMut()) {
        let mut job: &mut dyn FnMut() = &mut job;
        // SAFETY: `game_job` runs the closure during this call.
        unsafe { job_hook((&raw mut job).cast()) };
        assert!(JOB.get().is_none(), "the job must not outlive the save");
    }

    fn add(entry: &mut Entry, solid: bool, flags: u32) -> u8 {
        let mut writer = [0_u8; 0x30];
        writer[0x2e] = if solid { 4 } else { 0 };
        // SAFETY: the stand-in reads only the entry, the hook only the writer's mode.
        unsafe { add_file_hook(writer.as_mut_ptr(), ptr::null(), (&raw mut *entry).cast(), flags) }
    }

    fn digest(count: usize) -> [u8; 16] {
        let list = PackageFileList {
            ptr: ptr::null(),
            cap: 0,
            count: u32::try_from(count).expect("count"),
        };
        let mut out = [0; 16];
        // SAFETY: a list and 16 writable bytes.
        unsafe { package_md5_hook(&raw const list, out.as_mut_ptr()) };
        out
    }

    /// Text that a high level compresses clearly better than a low one.
    fn text(seed: u32, len: usize) -> Vec<u8> {
        let mut state = seed;
        let mut out = Vec::with_capacity(len + 16);
        while out.len() < len {
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            out.extend_from_slice(format!("<attr id=\"{}\"/>", (state >> 16) % 5000).as_bytes());
        }
        out.truncate(len);
        out
    }

    fn files() -> Vec<Entry> {
        // Too small for our encoder, empty, one thread, several threads.
        [100, 0, MIN_MT_BYTES, 200_000, MIN_MULTI_WORKER_BYTES + 5]
            .into_iter()
            .zip(1..)
            .map(|(len, seed)| Entry::new(text(seed, len)))
            .collect()
    }

    fn md5_of(files: &[Entry]) -> [u8; 16] {
        let mut hash = Md5::new();
        for file in files {
            hash.update(&file.data);
        }
        hash.finalize().into()
    }

    /// The archive that the game would write from these files.
    fn package(files: &[Entry], digest: [u8; 16]) -> Vec<u8> {
        let mut out = Vec::from(*b"LSPK");
        out.extend_from_slice(&18_u32.to_le_bytes());
        out.resize(22, 0);
        out.extend_from_slice(&digest);
        out.extend_from_slice(&1_u16.to_le_bytes());
        let mut records = Vec::new();
        for (file, name) in files.iter().zip(b'a'..) {
            let zstd = file.packed.starts_with(&[0x28, 0xb5, 0x2f, 0xfd]);
            let offset = lspk::push_payload(&mut out, &file.packed) as u64;
            let (method, raw) = if zstd { (3_u64, file.data.len()) } else { (0, 0) };
            let mut record = [0; lspk::ENTRY_LEN];
            record[0] = name;
            record[256..264].copy_from_slice(&(offset | method << 56).to_le_bytes());
            record[264..268].copy_from_slice(&u32::try_from(file.packed.len()).expect("size").to_le_bytes());
            record[268..272].copy_from_slice(&u32::try_from(raw).expect("size").to_le_bytes());
            records.push(record);
        }
        lspk::finish(&mut out, &records).expect("file list");
        out
    }

    /// Finishes the save as the game does, with its temporary folder and final path next to each other.
    fn transfer(path: &std::path::Path, ok: bool) {
        let text = path.to_str().expect("path").as_bytes();
        let len = u32::try_from(text.len()).expect("length").to_le_bytes();
        let mut descriptor = [0_u8; 0x30];
        descriptor[0x18..0x20].copy_from_slice(&(text.as_ptr() as usize).to_le_bytes());
        descriptor[0x28..0x2c].copy_from_slice(&len);
        descriptor[0x2c..0x30].copy_from_slice(&len);
        let source = if ok { descriptor.as_ptr() } else { ptr::null() };
        // SAFETY: laid out like the game's descriptor.
        let done = unsafe { transfer_hook(source, descriptor.as_ptr(), ptr::null(), 0, ptr::null()) };
        assert_eq!(done, u8::from(ok));
    }

    #[test]
    fn a_whole_save_keeps_every_byte_also_after_the_repack() {
        let _one = repack::ONE_SAVE.lock();
        game();
        let folder = std::env::temp_dir().join(format!("FasterSaving-test-{}", std::process::id()));
        std::fs::create_dir_all(&folder).expect("folder");
        let path = folder.join("Quicksave.lsv");
        let mut files = files();
        let expected = md5_of(&files);
        let mut archive = Vec::new();
        save(|| {
            for file in &mut files {
                assert_eq!(add(file, false, 0x23), 1);
            }
            assert_eq!(digest(files.len()), expected);
            archive = package(&files, expected);
            std::fs::write(&path, &archive).expect("save");
            transfer(&path, true);
        });
        // The game's encoder got only the small file, and its own hash was not needed.
        assert_eq!(calls(), [("compress", 100)]);
        for file in &files {
            assert!(file.unpacked() == file.data);
        }

        let start = std::time::Instant::now();
        while std::fs::metadata(&path).expect("save").len() == archive.len() as u64 {
            assert!(start.elapsed().as_secs() < 60, "no repack");
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        let repacked = std::fs::read(&path).expect("save");
        assert!(repacked.len() < archive.len());
        let (header, entries) = lspk::parse(&repacked).expect("archive");
        assert_eq!(header.get(22..38), Some(expected.as_slice()));
        assert_eq!(entries.len(), files.len());
        for (entry, file) in entries.iter().zip(&files) {
            let disk = &repacked[entry.offset..entry.offset + entry.disk_len];
            let raw = if entry.method == 3 {
                decompress(disk, entry.raw_len)
            } else {
                disk.to_vec()
            };
            assert!(raw == file.data);
        }

        // A failed save and a save that a newer one follows stay as they are.
        std::fs::write(&path, &archive).expect("save");
        save(|| transfer(&path, false));
        save(|| transfer(&path, true));
        // SAFETY: the stand-in uses no pointer.
        unsafe { request_hook(ptr::null_mut(), ptr::null_mut(), ptr::null(), 1, 40) };
        assert_eq!(calls(), [("request", 41)]);
        std::thread::sleep(std::time::Duration::from_millis(900));
        assert!(std::fs::read(&path).expect("save") == archive);
        assert_eq!(
            std::fs::read_dir(&folder).expect("folder").count(),
            1,
            "temporary file left"
        );
        std::fs::remove_dir_all(&folder).expect("clean up");
    }

    #[test]
    fn the_game_hashes_the_package_when_a_file_was_not_seen_whole() {
        let _one = repack::ONE_SAVE.lock();
        game();
        let theirs = [0xaa; 16];
        assert_eq!(digest(0), theirs, "outside a save");
        let check = |name: &str, change: &dyn Fn(&mut Vec<Entry>) -> usize| {
            let mut files = vec![Entry::new(text(1, 50_000)), Entry::new(text(2, 10))];
            save(|| assert_eq!(digest(change(&mut files)), theirs, "{name}"));
        };
        let add_all = |files: &mut Vec<Entry>, solid, flags| {
            for file in &mut *files {
                add(file, solid, flags);
            }
            files.len()
        };
        check("failed file", &|files| {
            files[0].ok = 0;
            add_all(files, false, 0x23)
        });
        check("solid archive", &|files| add_all(files, true, 0x23));
        check("other flags", &|files| add_all(files, false, 0x21));
        check("another count", &|files| add_all(files, false, 0x23) + 1);
        check("lost input", &|files| {
            let count = add_all(files, false, 0x23);
            // SAFETY: the hook and the stand-in accept a null input.
            unsafe { compress_hook(ptr::null(), 5, ptr::null_mut(), ptr::null_mut(), 3) };
            count
        });
        // The next save works again.
        let mut files = files();
        save(|| {
            for file in &mut files {
                add(file, false, 0x23);
            }
            assert_eq!(digest(files.len()), md5_of(&files));
        });
        calls();
    }

    #[test]
    fn the_game_compresses_what_our_encoder_cannot() {
        game();
        let data = text(9, MIN_MT_BYTES);
        let mut packed = vec![0; data.len()];
        let mut run = |capacity: usize, flags: u32| {
            let mut len = capacity;
            // SAFETY: `capacity` is at most the length of the buffer.
            let ok = unsafe { compress_hook(data.as_ptr(), data.len(), packed.as_mut_ptr(), &raw mut len, flags) };
            (ok, len, calls().len())
        };
        assert_eq!(run(data.len(), 0x12), (1, data.len(), 1), "another format");
        assert_eq!(run(64, 3), (0, 64, 1), "no room: the game sees its own capacity");
        assert_eq!(run(0, 3), (0, 0, 1), "no capacity");
        let (ok, len, theirs) = run(data.len(), 3);
        assert_eq!((ok, theirs), (1, 0));
        assert!(decompress(&packed[..len], data.len()) == data);
    }

    #[test]
    fn raw_values_are_a_valid_uncompressed_block() {
        game();
        let data = text(4, 0x1_0001);
        let run = |len: usize| {
            let mut out = 0;
            // SAFETY: `len` is at most the length of the data.
            let ok = unsafe { values_raw_lz4f_hook(ptr::null_mut(), data.as_ptr(), len, &raw mut out) };
            (ok, out, calls())
        };
        assert_eq!(run(0x1_0000), (1, 0x1_0004, vec![]));
        TLS_DATA.with_borrow(|block| {
            assert_eq!(block[..4], 0x8001_0000_u32.to_le_bytes());
            assert!(block[4..] == data[..0x1_0000]);
        });
        assert_eq!(run(0), (7, 0, vec![("lz4f", 0)]));
        assert_eq!(run(0x1_0001), (7, 0, vec![("lz4f", 0x1_0001)]), "larger than a block");
        TLS_FAILS.set(true);
        assert_eq!(run(5), (7, 0, vec![("lz4f", 5)]), "no buffer");
        TLS_FAILS.set(false);
    }

    #[test]
    fn arrays_double_and_names_are_found_once() {
        game();
        let grow = |capacity: u32, requested: usize| {
            let mut array = [0_u8; 16];
            array[8..12].copy_from_slice(&capacity.to_le_bytes());
            // SAFETY: the hook reads the capacity at +8.
            unsafe { grow_hook::<1>(array.as_mut_ptr(), requested) };
            calls()
        };
        assert_eq!(grow(0x10_0000, 0x10_4000), [("grow", 0x20_0000)]);
        assert_eq!(grow(0x1000, 0x5000), [("grow", 0x5000)]);
        assert_eq!(grow(u32::MAX, 5), [("grow", u32::MAX as usize)]);

        let mut ids = [12_u32, 34];
        let mut row = [0_u8; 16];
        row[..8].copy_from_slice(&(ids.as_mut_ptr() as usize).to_le_bytes());
        row[12] = 2;
        let mut table = [0_u8; 16];
        table[..8].copy_from_slice(&(row.as_ptr() as usize).to_le_bytes());
        table[8] = 1;
        let find = |name: u32| {
            // SAFETY: laid out like the game's table, whose stand-in always answers 1.
            let index = unsafe { name_hook(table.as_ptr(), &raw const name) };
            (index, calls().len())
        };
        assert_eq!([find(34), find(34)], [(1, 1), (1, 0)]);
        // Another save reuses the address of the table for other names.
        ids[1] = 56;
        std::hint::black_box(&mut ids);
        assert_eq!(find(34), (1, 1));
        // SAFETY: nulls are allowed.
        assert_eq!(unsafe { name_hook(ptr::null(), ptr::null()) }, u32::MAX);
    }

    #[test]
    fn stale_name_hint_must_resolve_to_the_live_fixed_string() {
        let ids = [12_u32, 34];
        let mut row = [0_u8; 16];
        let mut table = [0_u8; 16];
        // SAFETY: these arrays hold one bucket, two IDs and the table header for this test.
        unsafe {
            row.as_mut_ptr().cast::<*const u32>().write_unaligned(ids.as_ptr());
            row.as_mut_ptr().add(12).cast::<u16>().write_unaligned(2);
            table.as_mut_ptr().cast::<*const u8>().write_unaligned(row.as_ptr());
            table.as_mut_ptr().add(8).cast::<u32>().write_unaligned(1);
            assert!(name_matches(table.as_ptr(), 1, 34));
            assert!(!name_matches(table.as_ptr(), 1, 12));
            assert!(!name_matches(table.as_ptr(), 2, 34));
            assert!(!name_matches(table.as_ptr(), 1 << 16, 12));
        }
    }

    #[test]
    fn aborted_pipeline_ignores_late_chunks_and_rejects_wrong_size() {
        let _one = repack::ONE_SAVE.lock();
        let tx = md5_tx().expect("MD5 worker");
        tx.send(Md5Cmd::Reset(1)).expect("first");
        tx.send(Md5Cmd::Chunk(1, b"aborted".to_vec())).expect("queue");
        tx.send(Md5Cmd::Reset(2)).expect("second");
        tx.send(Md5Cmd::Chunk(1, b"late".to_vec())).expect("late");
        tx.send(Md5Cmd::Chunk(2, Vec::new())).expect("empty");
        tx.send(Md5Cmd::Chunk(2, b"abc".to_vec())).expect("data");
        let job = Job {
            generation: 2,
            count: 2,
            bytes: 3,
            in_entry: false,
            md5_valid: true,
        };
        // RFC 1321 test vector for "abc"; an empty first entry still counts.
        let expected = 0x9001_5098_3cd2_4fb0_d696_3f7d_28e1_7f72_u128.to_be_bytes();
        assert_eq!(pipeline_digest(job, 1), None);
        assert_eq!(pipeline_digest(job, 2), Some(expected));
        tx.send(Md5Cmd::Reset(4)).expect("borrowed");
        let mut data = vec![23; MIN_MULTI_WORKER_BYTES];
        let mut reference = Md5::new();
        reference.update(&data);
        JOB.set(Some(Job {
            generation: 4,
            in_entry: true,
            md5_valid: true,
            ..Job::default()
        }));
        pipe_md5_feed(&data, || ());
        data.fill(0);
        let mut borrowed = JOB.take().expect("job");
        borrowed.in_entry = false;
        assert_eq!(pipeline_digest(borrowed, 1), Some(reference.finalize().into()));
        borrowed.md5_valid = false;
        assert_eq!(pipeline_digest(borrowed, 1), None);
        tx.send(Md5Cmd::Reset(3)).expect("third");
        tx.send(Md5Cmd::Chunk(3, b"ab".to_vec())).expect("truncated");
        assert_eq!(
            pipeline_digest(
                Job {
                    generation: 3,
                    count: 1,
                    ..job
                },
                1
            ),
            None
        );
    }

    #[test]
    fn round_trips_with_standard_zstd_decoder() {
        let mut input = Vec::with_capacity(2 * 1024 * 1024);
        for i in 0_u32..524_288 {
            input.extend_from_slice(&i.wrapping_mul(17).to_le_bytes());
        }
        let mut dst = vec![0_u8; input.len().saturating_add(64 * 1024)];
        let written = compress_zstd(&input, &mut dst, 9).expect("zstd compress");
        assert!(written < input.len());

        let mut out = vec![0_u8; input.len()];
        // SAFETY: `dst[..written]` and `out` are valid buffers.
        let decoded = unsafe {
            ZSTD_decompress(
                out.as_mut_ptr().cast::<c_void>(),
                out.len(),
                dst.as_ptr().cast::<c_void>(),
                written,
            )
        };
        // SAFETY: `decoded` is the return code from `ZSTD_decompress`.
        let is_err = unsafe { ZSTD_isError(decoded) };
        if is_err != 0 {
            // SAFETY: `ZSTD_getErrorName` returns a static NUL-terminated string.
            let name = unsafe { core::ffi::CStr::from_ptr(ZSTD_getErrorName(decoded)) };
            assert_eq!(is_err, 0, "decode error: {name:?}");
        }
        assert_eq!(decoded, input.len());
        assert_eq!(out, input);
    }
}
