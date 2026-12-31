//! After a restart of the PC, a load waits for the disk. This notes which parts of the paks a load reads, and reads the
//! same parts once the next main menu is up, so Windows has them in its cache. The game never gets this data from here.

use core::mem;
use std::{
    collections::BTreeMap,
    env,
    fmt::Write as _,
    fs,
    io::{self, Read, Seek, SeekFrom},
    path::{Path, PathBuf},
    sync::{
        Mutex, PoisonError,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

use windows_sys::{
    Win32::{
        Foundation::HANDLE,
        Storage::FileSystem::{FILE_CURRENT, ReadFile, SetFilePointerEx},
        System::{
            IO::OVERLAPPED,
            SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX},
        },
    },
    core::BOOL,
};

use crate::{
    Game, hot,
    image::{self, Import},
    paks, patch,
    state::{RUNNING, STARTED, client_state, server_works},
};

const MENU: u32 = 7;
/// Parts closer together than this are read as one.
const GAP: u64 = 0x4_0000;
const BLOCK: u64 = 4 * 1024 * 1024;
/// Memory that must stay available.
const SPARE: u64 = 4 << 30;
const MOST_READS: usize = 1_000_000;

/// Start and end of parts, by pak.
type Parts = BTreeMap<String, Vec<(u64, u64)>>;

static ON: AtomicBool = AtomicBool::new(false);
/// Whether a thread is waiting for the end of a loading screen, or doing its work after it.
static BUSY: AtomicBool = AtomicBool::new(false);
static FETCHED: AtomicBool = AtomicBool::new(false);
/// Handle, start and length of each read of this load.
static READS: Mutex<Vec<(usize, u64, u32)>> = Mutex::new(Vec::new());

/// Needs `keep_paks`, which knows the pak of each handle.
///
/// # Safety
/// As [`image::replace`].
pub(crate) unsafe fn install(game: &Game) -> Result<(), patch::Error> {
    // SAFETY: same signature (caller for the rest).
    unsafe { image::replace(game, &[(Import::ReadFile, read as *const () as usize)])? };
    ON.store(true, Ordering::Relaxed);
    Ok(())
}

unsafe extern "system" fn read(
    file: HANDLE,
    buffer: *mut u8,
    length: u32,
    done: *mut u32,
    overlapped: *mut OVERLAPPED,
) -> BOOL {
    if overlapped.is_null()
        && STARTED.load(Ordering::Relaxed)
        && server_works(client_state())
        && paks::is_pak(file as usize)
    {
        let mut at = 0;
        // SAFETY: a pak the game has open; a move by 0 only asks for the position.
        if unsafe { SetFilePointerEx(file, 0, &raw mut at, FILE_CURRENT) } != 0 {
            let mut reads = READS.lock().unwrap_or_else(PoisonError::into_inner);
            if let (Ok(at), true) = (u64::try_from(at), reads.len() < MOST_READS) {
                reads.push((file as usize, at, length));
            }
            drop(reads);
            // After a reload, a newer copy sees the end of loading screens, but this one still sees the reads.
            if hot::retired() {
                loading_ends();
            }
        }
    }
    // SAFETY: the original call.
    unsafe { ReadFile(file, buffer, length, done, overlapped) }
}

/// Called in every tick at the end of a loading screen, for the main menu and for a level. The thread ends soon after
/// that: the game's state must not be read while the game quits.
pub(crate) fn loading_ends() {
    if !ON.load(Ordering::Relaxed) || BUSY.swap(true, Ordering::AcqRel) {
        return;
    }
    // hot: read_ahead stays active across reloads, and the thread ends after the loading screen.
    let _ = thread::Builder::new().spawn(|| {
        let state = loop {
            thread::sleep(Duration::from_millis(200));
            let state = client_state();
            if !server_works(state) {
                break state;
            }
        };
        let reads = mem::take(&mut *READS.lock().unwrap_or_else(PoisonError::into_inner));
        if let Some(local) = env::var_os("LOCALAPPDATA") {
            let list = PathBuf::from(local).join("FasterStartupAndLoading").join("reads");
            if state == RUNNING && !reads.is_empty() {
                note(&list, &reads);
            } else if state == MENU && !FETCHED.swap(true, Ordering::Relaxed) {
                fetch_noted(&list);
            }
        }
        BUSY.store(false, Ordering::Release);
    });
}

fn note(list: &Path, reads: &[(usize, u64, u32)]) {
    let parts = merge(
        reads
            .iter()
            .filter_map(|&(file, at, length)| Some((paks::path(file)?, at, at.checked_add(length.into())?))),
    );
    let saved = save(list, &parts);
    crate::log::line(format_args!("read_ahead: {} MB noted, {saved:?}", size(&parts) >> 20));
}

fn fetch_noted(list: &Path) {
    let start = Instant::now();
    let parts = load(list);
    let done = if available() > size(&parts).saturating_add(SPARE) {
        fetch(&parts)
    } else {
        0
    };
    crate::log::line(format_args!(
        "read_ahead: {} MB read in {} ms",
        done >> 20,
        start.elapsed().as_millis()
    ));
}

fn available() -> u64 {
    let mut status = MEMORYSTATUSEX {
        dwLength: 64,
        ..MEMORYSTATUSEX::default()
    };
    // SAFETY: the struct has the size it says.
    if unsafe { GlobalMemoryStatusEx(&raw mut status) } == 0 {
        return 0;
    }
    status.ullAvailPhys
}

fn merge(reads: impl Iterator<Item = (String, u64, u64)>) -> Parts {
    let mut parts = Parts::new();
    for (pak, start, end) in reads {
        parts.entry(pak).or_default().push((start, end));
    }
    for list in parts.values_mut() {
        list.sort_unstable();
        list.dedup_by(|next, last| {
            let near = next.0 <= last.1.saturating_add(GAP);
            if near {
                last.1 = last.1.max(next.1);
            }
            near
        });
    }
    parts
}

fn size(parts: &Parts) -> u64 {
    parts
        .values()
        .flatten()
        .fold(0, |sum, (start, end)| sum.saturating_add(end.saturating_sub(*start)))
}

fn save(list: &Path, parts: &Parts) -> io::Result<()> {
    let mut text = String::new();
    for (pak, list) in parts {
        for (start, end) in list {
            let _ = writeln!(text, "{start} {end} {pak}");
        }
    }
    if let Some(folder) = list.parent() {
        fs::create_dir_all(folder)?;
    }
    fs::write(list, text)
}

/// Damaged lines are left out.
fn load(list: &Path) -> Parts {
    let text = fs::read_to_string(list).unwrap_or_default();
    merge(text.lines().filter_map(|line| {
        let mut words = line.splitn(3, ' ');
        let (start, end) = (words.next()?.parse().ok()?, words.next()?.parse().ok()?);
        Some((words.next()?.to_owned(), start, end))
    }))
}

/// Reads the parts and throws them away. Returns the number of bytes.
fn fetch(parts: &Parts) -> u64 {
    let mut buffer = Vec::new();
    let mut total = 0_u64;
    for (pak, list) in parts {
        let Ok(mut file) = fs::File::open(pak) else {
            continue;
        };
        for &(start, end) in list {
            if file.seek(SeekFrom::Start(start)).is_err() {
                continue;
            }
            let mut left = end.saturating_sub(start);
            while left > 0 {
                buffer.clear();
                match (&mut file).take(left.min(BLOCK)).read_to_end(&mut buffer) {
                    Ok(done) if done > 0 => {
                        let done = done as u64;
                        left = left.saturating_sub(done);
                        total = total.saturating_add(done);
                    }
                    _ => break,
                }
            }
        }
    }
    total
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::in_state;

    #[test]
    fn notes_reads_of_paks_while_the_game_loads() {
        let root = env::temp_dir().join(format!("load-speedup-noted-{}", std::process::id()));
        fs::create_dir_all(&root).unwrap();
        let (pak, other) = (root.join("x.pak"), root.join("x.txt"));
        fs::write(&pak, "abcdefgh").unwrap();
        fs::write(&other, "12345678").unwrap();
        let (pak, other) = (paks::tests::open(&pak), paks::tests::open(&other));
        let ask = |file: HANDLE, expected: &[u8]| {
            let (mut bytes, mut done) = ([0; 3], 0);
            // SAFETY: an open file and a buffer of that size.
            let result = unsafe { read(file, bytes.as_mut_ptr(), 3, &raw mut done, core::ptr::null_mut()) };
            assert_ne!(result, 0);
            assert_eq!(bytes, expected, "the game gets what it asked for");
        };
        let loading = 24;
        assert!(server_works(loading) && !server_works(RUNNING));
        STARTED.store(true, Ordering::Relaxed);
        in_state(RUNNING, || ask(pak, b"abc"));
        in_state(loading, || {
            ask(pak, b"def");
            ask(other, b"123");
        });
        assert_eq!(*READS.lock().unwrap(), [(pak as usize, 3, 3)]);
    }

    #[test]
    fn reads_the_same_parts_again() {
        let root = env::temp_dir().join(format!("load-speedup-ahead-{}", std::process::id()));
        let pak = root.join("a b.pak");
        fs::create_dir_all(&root).unwrap();
        fs::write(&pak, vec![1; 3 << 20]).unwrap();
        let pak = pak.to_str().unwrap();
        let far = 2 << 20;
        let parts = merge(
            [
                (far, far + 10),
                (100, 200),
                (0, 50),
                (150, 160),
                (far + (1 << 19), 9 << 20),
            ]
            .map(|(start, end)| (pak.to_owned(), start, end))
            .into_iter(),
        );
        assert_eq!(
            parts.values().flatten().copied().collect::<Vec<_>>(),
            [(0, 200), (far, far + 10), (far + (1 << 19), 9 << 20)]
        );
        let list = root.join("new").join("reads");
        assert!(load(&list).is_empty());
        save(&list, &parts).unwrap();
        assert_eq!(load(&list), parts);
        assert_eq!(fetch(&parts), 210 + (1 << 19), "stops at the end of the file");
        fs::write(&list, "x\n5 6\n7 8 missing.pak\n").unwrap();
        assert_eq!(fetch(&load(&list)), 0);
        fs::remove_dir_all(&root).unwrap();
    }
}
