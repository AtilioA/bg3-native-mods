//! External CPU sampler: records call stacks only for threads that used CPU since the last look.
//!
//! usage: load-profiler <exe name> <seconds> <out file> [interval ms]
//! Waits for the process to appear, so it can be started before the game.

use std::collections::{HashMap, HashSet};
use std::ffi::c_void;
use std::io::{BufWriter, Write};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, INVALID_HANDLE_VALUE};
use windows_sys::Win32::System::Diagnostics::Debug::{
    AddrModeFlat, GetThreadContext, ReadProcessMemory, StackWalk64, SymFunctionTableAccess64,
    SymGetModuleBase64, SymInitializeW, SymLoadModuleExW, SymSetOptions, CONTEXT, STACKFRAME64,
};
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, Module32FirstW, Module32NextW, Process32FirstW, Process32NextW,
    Thread32First, Thread32Next, MODULEENTRY32W, PROCESSENTRY32W, TH32CS_SNAPMODULE,
    TH32CS_SNAPPROCESS, TH32CS_SNAPTHREAD, THREADENTRY32,
};
use windows_sys::Win32::System::Threading::{
    OpenProcess, OpenThread, ResumeThread, SuspendThread, PROCESS_QUERY_INFORMATION,
    PROCESS_VM_READ, THREAD_GET_CONTEXT, THREAD_QUERY_INFORMATION, THREAD_SUSPEND_RESUME,
};
use windows_sys::Win32::System::WindowsProgramming::QueryThreadCycleTime;

const AMD64: u32 = 0x8664;
const CONTEXT_FULL_AMD64: u32 = 0x0010_000B;
const STACK_COPY: usize = 48 * 1024;
const MAX_FRAMES: usize = 48;
/// Cycles below this are just the cost of waking up, not work.
const BUSY_CYCLES: u64 = 100_000;

#[repr(C, align(16))]
struct Aligned(CONTEXT);

/// Copy of the sampled thread's stack, so the thread is only stopped for the copy.
struct StackCopy {
    base: u64,
    bytes: Vec<u8>,
    len: usize,
}
static STACK: Mutex<StackCopy> = Mutex::new(StackCopy {
    base: 0,
    bytes: Vec::new(),
    len: 0,
});

fn read_remote(process: HANDLE, at: u64, out: *mut c_void, size: usize) -> usize {
    let mut got = 0;
    // SAFETY: `out` holds `size` bytes for every caller; the remote read fails cleanly on bad addresses.
    unsafe { ReadProcessMemory(process, at as *const c_void, out, size, &mut got) };
    got
}

unsafe extern "system" fn read_memory(
    process: HANDLE,
    at: u64,
    out: *mut c_void,
    size: u32,
    got: *mut u32,
) -> i32 {
    if let Ok(stack) = STACK.lock() {
        if at >= stack.base && at + u64::from(size) <= stack.base + stack.len as u64 {
            let offset = (at - stack.base) as usize;
            // SAFETY: the range was just checked against the copy; dbghelp gives a buffer of `size` bytes.
            unsafe {
                std::ptr::copy_nonoverlapping(
                    stack.bytes.as_ptr().add(offset),
                    out.cast::<u8>(),
                    size as usize,
                );
                *got = size;
            }
            return 1;
        }
    }
    let n = read_remote(process, at, out, size as usize);
    // SAFETY: dbghelp passes a valid counter.
    unsafe { *got = n as u32 };
    i32::from(n == size as usize)
}

fn name(raw: &[u16]) -> String {
    String::from_utf16_lossy(&raw[..raw.iter().position(|&c| c == 0).unwrap_or(raw.len())])
}

fn find_process(wanted: &str) -> Option<u32> {
    // SAFETY: plain toolhelp enumeration with a correctly sized entry.
    unsafe {
        let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snapshot == INVALID_HANDLE_VALUE {
            return None;
        }
        let mut entry: PROCESSENTRY32W = std::mem::zeroed();
        entry.dwSize = size_of::<PROCESSENTRY32W>() as u32;
        let mut more = Process32FirstW(snapshot, &mut entry);
        let mut found = None;
        while more != 0 && found.is_none() {
            if name(&entry.szExeFile).eq_ignore_ascii_case(wanted) {
                found = Some(entry.th32ProcessID);
            }
            more = Process32NextW(snapshot, &mut entry);
        }
        CloseHandle(snapshot);
        found
    }
}

fn threads_of(pid: u32) -> Vec<u32> {
    let mut out = Vec::new();
    // SAFETY: as above.
    unsafe {
        let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0);
        if snapshot == INVALID_HANDLE_VALUE {
            return out;
        }
        let mut entry: THREADENTRY32 = std::mem::zeroed();
        entry.dwSize = size_of::<THREADENTRY32>() as u32;
        let mut more = Thread32First(snapshot, &mut entry);
        while more != 0 {
            if entry.th32OwnerProcessID == pid {
                out.push(entry.th32ThreadID);
            }
            more = Thread32Next(snapshot, &mut entry);
        }
        CloseHandle(snapshot);
    }
    out
}

/// Loads modules that appeared since the last call and writes them to the output.
fn load_modules(
    process: HANDLE,
    pid: u32,
    known: &mut HashSet<u64>,
    out: &mut impl Write,
) -> std::io::Result<()> {
    // SAFETY: as above; dbghelp is only used from this thread.
    unsafe {
        let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPMODULE, pid);
        if snapshot == INVALID_HANDLE_VALUE {
            return Ok(());
        }
        let mut entry: MODULEENTRY32W = std::mem::zeroed();
        entry.dwSize = size_of::<MODULEENTRY32W>() as u32;
        let mut more = Module32FirstW(snapshot, &mut entry);
        while more != 0 {
            let base = entry.modBaseAddr as u64;
            if known.insert(base) {
                SymLoadModuleExW(
                    process,
                    std::ptr::null_mut(),
                    entry.szExePath.as_ptr(),
                    entry.szModule.as_ptr(),
                    base,
                    entry.modBaseSize,
                    std::ptr::null(),
                    0,
                );
                writeln!(
                    out,
                    "M {base:x} {:x} {}",
                    entry.modBaseSize,
                    name(&entry.szModule)
                )?;
            }
            more = Module32NextW(snapshot, &mut entry);
        }
        CloseHandle(snapshot);
    }
    Ok(())
}

fn sample(process: HANDLE, thread: HANDLE, frames: &mut Vec<u64>) {
    frames.clear();
    // SAFETY: the thread is resumed on every path after a successful suspend; the walk uses the copied stack.
    unsafe {
        let mut context: Aligned = std::mem::zeroed();
        context.0.ContextFlags = CONTEXT_FULL_AMD64;
        if SuspendThread(thread) == u32::MAX {
            return;
        }
        let ok = GetThreadContext(thread, &mut context.0) != 0;
        if ok {
            if let Ok(mut stack) = STACK.lock() {
                stack.bytes.resize(STACK_COPY, 0);
                stack.base = context.0.Rsp;
                let at = stack.bytes.as_mut_ptr().cast();
                let mut size = STACK_COPY;
                stack.len = 0;
                // Near the top of a stack the full copy fails, so try shorter ones.
                while size >= 1024 && stack.len == 0 {
                    if read_remote(process, context.0.Rsp, at, size) == size {
                        stack.len = size;
                    }
                    size /= 2;
                }
            }
        }
        ResumeThread(thread);
        if !ok {
            return;
        }
        let mut frame: STACKFRAME64 = std::mem::zeroed();
        frame.AddrPC.Offset = context.0.Rip;
        frame.AddrPC.Mode = AddrModeFlat;
        frame.AddrStack.Offset = context.0.Rsp;
        frame.AddrStack.Mode = AddrModeFlat;
        frame.AddrFrame.Offset = context.0.Rbp;
        frame.AddrFrame.Mode = AddrModeFlat;
        while frames.len() < MAX_FRAMES {
            let more = StackWalk64(
                AMD64,
                process,
                thread,
                &mut frame,
                (&raw mut context.0).cast(),
                Some(read_memory),
                Some(SymFunctionTableAccess64),
                Some(SymGetModuleBase64),
                None,
            );
            if more == 0 || frame.AddrPC.Offset == 0 {
                break;
            }
            frames.push(frame.AddrPC.Offset);
        }
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().collect();
    let [_, exe, seconds, path, rest @ ..] = args.as_slice() else {
        return Err("usage: load-profiler <exe name> <seconds> <out file> [interval ms]".into());
    };
    let seconds: u64 = seconds.parse()?;
    let interval = Duration::from_millis(rest.first().map_or(Ok(4), |v| v.parse())?);
    let waited = Instant::now();
    let pid = loop {
        if let Some(pid) = find_process(exe) {
            break pid;
        }
        if waited.elapsed() > Duration::from_secs(120) {
            return Err("process did not appear within 120 s".into());
        }
        std::thread::sleep(Duration::from_millis(5));
    };
    let mut out = BufWriter::new(std::fs::File::create(path)?);
    // SAFETY: read-only access to the target; handles live until the program ends.
    let process = unsafe { OpenProcess(PROCESS_QUERY_INFORMATION | PROCESS_VM_READ, 0, pid) };
    if process.is_null() {
        return Err("cannot open the process".into());
    }
    // SAFETY: called once, before any other dbghelp function. 0x4 = load symbols lazily.
    unsafe {
        SymSetOptions(0x4);
        SymInitializeW(process, std::ptr::null(), 0);
    }
    let start = Instant::now();
    let mut modules = HashSet::new();
    let mut threads: HashMap<u32, (HANDLE, u64)> = HashMap::new();
    let mut frames = Vec::new();
    let mut refresh = Duration::ZERO;
    let mut samples = 0u64;
    while start.elapsed() < Duration::from_secs(seconds) {
        let now = start.elapsed();
        if now >= refresh {
            load_modules(process, pid, &mut modules, &mut out)?;
            let alive: HashSet<u32> = threads_of(pid).into_iter().collect();
            if alive.is_empty() {
                break;
            }
            threads.retain(|id, (handle, _)| {
                let keep = alive.contains(id);
                if !keep {
                    // SAFETY: opened below and not used again.
                    unsafe { CloseHandle(*handle) };
                }
                keep
            });
            for id in alive {
                threads.entry(id).or_insert_with(|| {
                    // SAFETY: may return null, which is skipped when sampling.
                    let handle = unsafe {
                        OpenThread(
                            THREAD_SUSPEND_RESUME | THREAD_GET_CONTEXT | THREAD_QUERY_INFORMATION,
                            0,
                            id,
                        )
                    };
                    (handle, 0)
                });
            }
            refresh = now + Duration::from_millis(500);
        }
        for (id, (handle, last)) in &mut threads {
            if handle.is_null() {
                continue;
            }
            let mut cycles = 0;
            // SAFETY: valid handle with query rights.
            if unsafe { QueryThreadCycleTime(*handle, &mut cycles) } == 0 {
                continue;
            }
            let used = cycles.saturating_sub(*last);
            *last = cycles;
            if used < BUSY_CYCLES {
                continue;
            }
            sample(process, *handle, &mut frames);
            write!(out, "S {} {id} {used}", now.as_micros())?;
            for pc in &frames {
                write!(out, " {pc:x}")?;
            }
            writeln!(out)?;
            samples += 1;
        }
        std::thread::sleep(interval);
    }
    out.flush()?;
    println!(
        "pid {pid}: {samples} samples, {} modules, {:.1} s",
        modules.len(),
        start.elapsed().as_secs_f64()
    );
    Ok(())
}
