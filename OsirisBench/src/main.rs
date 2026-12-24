//! Times `COsiris::Load` on an extracted story file, outside the game.
//!
//! usage: osiris-bench <copy of Osiris.dll> <story file> [malloc|bump] [block bytes]

use std::ffi::{c_char, c_void, CStr};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering::Relaxed};
use std::time::Instant;

use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};

static ALLOCS: AtomicU64 = AtomicU64::new(0);
static BYTES: AtomicU64 = AtomicU64::new(0);
static FREES: AtomicU64 = AtomicU64::new(0);
static BUMP: AtomicBool = AtomicBool::new(false);
static NEXT: AtomicUsize = AtomicUsize::new(0);
static END: AtomicUsize = AtomicUsize::new(0);
static READS: AtomicU64 = AtomicU64::new(0);

extern "C" {
    fn malloc(size: usize) -> *mut c_void;
    fn free(at: *mut c_void);
}

unsafe extern "C" fn alloc(_: *mut c_void, size: usize, _: usize) -> *mut c_void {
    ALLOCS.fetch_add(1, Relaxed);
    BYTES.fetch_add(size as u64, Relaxed);
    if BUMP.load(Relaxed) {
        // Single threaded on purpose: shows the cost of loading without a real allocator.
        let at = (NEXT.load(Relaxed) + 15) & !15;
        assert!(at + size <= END.load(Relaxed), "arena full");
        NEXT.store(at + size, Relaxed);
        return at as *mut c_void;
    }
    malloc(size.max(1))
}
unsafe extern "C" fn release(_: *mut c_void, at: *mut c_void, _: usize) {
    FREES.fetch_add(1, Relaxed);
    if !BUMP.load(Relaxed) {
        free(at);
    }
}
unsafe extern "C" fn unexpected() {
    eprintln!("unexpected virtual call");
    std::process::exit(3);
}

#[repr(C)]
struct Memory {
    vtable: *const [*const c_void; 6],
    data: *const u8,
    len: usize,
    pos: usize,
}
unsafe extern "C" fn valid(_: *mut Memory) -> bool {
    true
}
unsafe extern "C" fn read(this: *mut Memory, out: *mut u8, size: usize) -> usize {
    READS.fetch_add(1, Relaxed);
    let m = &mut *this;
    let n = size.min(m.len - m.pos);
    std::ptr::copy_nonoverlapping(m.data.add(m.pos), out, n);
    m.pos += n;
    n
}
unsafe extern "C" fn yes() -> bool {
    true
}
unsafe extern "C" fn error(text: *const c_char) {
    eprintln!("osiris: {}", CStr::from_ptr(text).to_string_lossy());
}
static NOTES: AtomicU64 = AtomicU64::new(0);
unsafe extern "C" fn note() {
    NOTES.fetch_add(1, Relaxed);
}
unsafe extern "C" fn check(ok: bool, text: *const c_char, _: bool) {
    if !ok {
        eprintln!("assert: {}", CStr::from_ptr(text).to_string_lossy());
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().collect();
    let data = std::fs::read(&args[2])?;
    let block: usize = args.get(4).map_or(Ok(0x10000), |v| v.parse())?;
    if args.get(3).is_some_and(|m| m == "bump") {
        let arena = vec![1u8; 3 << 30].leak(); // touched, so page faults are not counted
        NEXT.store(arena.as_ptr() as usize, Relaxed);
        END.store(arena.as_ptr() as usize + arena.len(), Relaxed);
        BUMP.store(true, Relaxed);
    }
    unsafe {
        let wide: Vec<u16> = args[1].encode_utf16().chain([0]).collect();
        let dll = LoadLibraryW(wide.as_ptr());
        assert!(!dll.is_null(), "cannot load Osiris.dll");
        let get = |name: &str| {
            let name = format!("{name}\0");
            GetProcAddress(dll, name.as_ptr()).unwrap_or_else(|| panic!("missing {name}"))
        };
        let bad = unexpected as *const c_void;
        let allocator_table = [alloc as *const c_void, release as *const c_void, bad, bad, bad, bad];
        let mut allocator = &raw const allocator_table;
        let create: extern "C" fn(*mut c_void) =
            std::mem::transmute(get("?CreateOsirisObject@COsiris@@SAXPEAVIMemoryAllocator@@@Z"));
        create((&raw mut allocator).cast());
        let osiris = *(get("?OsirisObject@COsiris@@2PEAV1@EA") as *const *mut c_void);
        let mut callbacks =
            [yes as *const c_void, yes as *const c_void, error as *const c_void, note as *const c_void, check as *const c_void];
        let register: extern "C" fn(*mut c_void, *mut c_void) =
            std::mem::transmute(get("?RegisterDIVFunctions@COsiris@@QEAAXPEAUTOsirisInitFunction@@@Z"));
        register(osiris, callbacks.as_mut_ptr().cast());

        let table = [bad, valid as *const c_void, bad, read as *const c_void, bad, bad];
        let mut io = Memory { vtable: &raw const table, data: data.as_ptr(), len: data.len(), pos: 0 };
        let mut buf = [0u64; 32];
        let construct: extern "C" fn(*mut c_void, *mut Memory, bool, u64, u8) -> *mut c_void =
            std::mem::transmute(get("??0COsiSmartBuf@@QEAA@PEAVCOsiSmartBufIO@@_N_KE@Z"));
        let load: extern "C" fn(*mut c_void, *mut c_void) -> bool =
            std::mem::transmute(get("?Load@COsiris@@QEAA_NAEAVCOsiSmartBuf@@@Z"));
        construct(buf.as_mut_ptr().cast(), &raw mut io, true, block as u64, 0);
        let start = Instant::now();
        let ok = load(osiris, buf.as_mut_ptr().cast());
        println!(
            "ok={ok} load={:.0} ms, read {:.1} of {:.1} MB in {} calls, {} allocs ({:.0} MB), {} frees, {} notes",
            start.elapsed().as_secs_f64() * 1e3,
            io.pos as f64 / 1e6,
            data.len() as f64 / 1e6,
            READS.load(Relaxed),
            ALLOCS.load(Relaxed),
            BYTES.load(Relaxed) as f64 / 1e6,
            FREES.load(Relaxed),
            NOTES.load(Relaxed)
        );
    }
    std::process::exit(0) // the arena and the engine object are left to the OS
}
