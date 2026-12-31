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
use crate::patch::{BytePatch, Plan};
use crate::zstd::Context;
use crate::{IDLE, function, hot, log, repack};
use md5::{Digest as _, Md5};

/// RVAs verified against `bg3_dx11.exe` 4.78.54.485 (`TimeDateStamp = 0x6afdb17e`, `SizeOfImage = 0x65b6000`).
pub(crate) const INNER_LZ4_SITES: [usize; 3] = [0x2a3_c454, 0x2a3_c4e9, 0x2a3_c5bc];
pub(crate) const INNER_LZ4_STOCK: [u8; 4] = [0x45, 0x8d, 0x41, 0x22]; // lea r8d, [r9 + 0x22]
const INNER_LZ4_FAST: [u8; 4] = [0x45, 0x8d, 0x41, 0x12]; // lea r8d, [r9 + 0x12]

pub(crate) const LSPK_COMPRESS_CALL: usize = 0x413_f71f;
pub(crate) const COMPRESS_BUFFER_FN: usize = 0x412_c920;

pub(crate) const PACKAGE_MD5_CALL: usize = 0x0ff_dab0;
pub(crate) const PACKAGE_MD5_FN: usize = 0x3c9_8020;

pub(crate) const VALUES_LZ4F_CALL: usize = 0x40f_dca1;
pub(crate) const LZ4F_UPDATE_FN: usize = 0x412_c450;
const GET_TLS_BUF_FN: usize = 0x412_d140;
const ENSURE_BUF_CAP_FN: usize = 0x412_ce80;

const ATTR_GROW_FN: usize = 0x410_4d90;
const NODE_GROW_FN: usize = 0x410_4ed0;
const KEY_GROW_FN: usize = 0x410_5010;
const NAME_FN: usize = 0x410_4740;
const REQUEST_FN: usize = 0x2a3_93c0;
const JOB_FN: usize = 0x2a3_c1e0;
const TRANSFER_FN: usize = 0x40e_65f0;
const ADD_FILE_FN: usize = 0x414_0000;

pub(crate) const GROW_SITES: [(usize, usize); 4] = [
    (0x40f_ba32, ATTR_GROW_FN),
    (0x40f_f96b, NODE_GROW_FN),
    (0x40f_fc98, NODE_GROW_FN),
    (0x40f_fd0b, KEY_GROW_FN),
];
pub(crate) const NAME_SITE: (usize, usize) = (0x40f_b9d9, NAME_FN);
pub(crate) const REQUEST_SITE: (usize, usize) = (0x426_692c, REQUEST_FN);
pub(crate) const JOB_SITE: (usize, usize) = (0x2a3_d1c9, JOB_FN);
pub(crate) const TRANSFER_SITE: (usize, usize) = (0x2a3_cce6, TRANSFER_FN);
pub(crate) const ADD_FILE_SITE: (usize, usize) = (0x2a3_c7e3, ADD_FILE_FN);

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
    let patches = INNER_LZ4_SITES.map(|site| BytePatch {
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
    let job = redirect(JOB_SITE, job_hook as *const (), "save job");
    if cfg.repack && job && redirect(REQUEST_SITE, request_hook as *const (), "save request") {
        redirect(TRANSFER_SITE, transfer_hook as *const (), "save transfer");
    }
    let pack = redirect(
        (LSPK_COMPRESS_CALL, COMPRESS_BUFFER_FN),
        compress_hook as *const (),
        "zstd",
    );
    let pipeline = job
        && pack
        && redirect(ADD_FILE_SITE, add_file_hook as *const (), "save entry")
        && redirect(
            (PACKAGE_MD5_CALL, PACKAGE_MD5_FN),
            package_md5_hook as *const (),
            "package md5",
        );
    PIPELINE.store(pipeline, Ordering::Release);
    redirect(NAME_SITE, name_hook as *const (), "names");
    for (site, target) in GROW_SITES {
        let hook = match target {
            ATTR_GROW_FN => grow_hook::<ATTR_GROW_FN>,
            NODE_GROW_FN => grow_hook::<NODE_GROW_FN>,
            _ => grow_hook::<KEY_GROW_FN>,
        };
        redirect((site, target), hook as *const (), "array growth");
    }
    redirect(
        (VALUES_LZ4F_CALL, LZ4F_UPDATE_FN),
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
    let orig_addr = base.wrapping_add(LZ4F_UPDATE_FN);
    let get_tls = base.wrapping_add(GET_TLS_BUF_FN);
    let ensure_cap = base.wrapping_add(ENSURE_BUF_CAP_FN);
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
unsafe extern "system" fn grow_hook<const TARGET: usize>(vec: *mut u8, requested: usize) {
    let addr = GAME.load(Ordering::Acquire).wrapping_add(TARGET);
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
        let intern = function!(GAME.load(Ordering::Acquire).wrapping_add(NAME_FN) => Intern);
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
    let orig = GAME.load(Ordering::Acquire).wrapping_add(COMPRESS_BUFFER_FN);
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
        let request = function!(GAME.load(Ordering::Acquire).wrapping_add(REQUEST_FN) => Request);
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
        let run = function!(GAME.load(Ordering::Acquire).wrapping_add(JOB_FN) => Run);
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
        let transfer = function!(GAME.load(Ordering::Acquire).wrapping_add(TRANSFER_FN) => Transfer);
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
                .wrapping_add(TRANSFER_SITE.0)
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
        let add = function!(GAME.load(Ordering::Acquire).wrapping_add(ADD_FILE_FN) => Add);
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
        let fallback = function!(GAME.load(Ordering::Acquire).wrapping_add(PACKAGE_MD5_FN) => PackageMd5Fn);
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
mod tests {
    use super::*;
    use zstd_sys::{ZSTD_decompress, ZSTD_getErrorName, ZSTD_isError};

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
