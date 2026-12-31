//! Repack one successfully transferred LSPK v18 archive after the save goes quiet.

use std::{
    io::Write,
    path::{Path, PathBuf},
    sync::{Condvar, Mutex, PoisonError, mpsc},
    time::{Duration, Instant, SystemTime},
};

use mod_core::{
    lspk::{self, Entry},
    repack_queue::{Queue, State},
};
use windows_sys::Win32::System::Threading::{GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_BELOW_NORMAL};
use zstd_sys::{ZSTD_compressBound, ZSTD_decompress, ZSTD_isError};

use crate::{
    cache::{self, CacheKey},
    log,
    zstd::Context,
};

const QUIET_DELAY: Duration = Duration::from_millis(500);

struct Task {
    path: PathBuf,
    level: i32,
    queued: Instant,
}

static QUEUE: Queue<Task> = Queue {
    state: Mutex::new(State::new()),
    wake: Condvar::new(),
};

/// Stops the pending and the running repack. Returns the generation of the new save.
pub(crate) fn cancel() -> u64 {
    QUEUE.cancel()
}

/// Repacks `path` later. `hooked` is an address inside a patched call.
pub(crate) fn schedule(path: PathBuf, generation: u64, level: i32, hooked: usize) {
    let task = Task {
        path,
        level,
        queued: Instant::now(),
    };
    QUEUE.schedule(generation, task, || {
        let (ready, started) = mpsc::channel();
        // hot: ends when nothing is pending. Until then, `hooked` on its stack makes every reload fail.
        let spawned = std::thread::Builder::new()
            .name("FasterSaving-repack".to_owned())
            .spawn(move || {
                let hold = [hooked; 4];
                std::hint::black_box(&hold);
                let _ = ready.send(());
                worker_loop();
                std::hint::black_box(&hold);
            });
        match spawned {
            // The save that schedules this also blocks a reload, so there is no gap between the two.
            Ok(_) => started.recv().is_ok(),
            Err(err) => {
                log::line(format_args!("repack: cannot start worker ({err})"));
                false
            }
        }
    });
}

fn worker_loop() {
    // SAFETY: lowers the scheduling priority of this coordinator only.
    unsafe {
        let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_BELOW_NORMAL);
    }
    while let Some((generation, task)) = QUEUE.next(|task| QUIET_DELAY.saturating_sub(task.queued.elapsed())) {
        repack_file(&task, generation);
        if QUEUE.cancelled(generation) {
            log::line(format_args!("repack: cancelled (new save started)"));
        }
    }
}

fn read_stamp(path: &Path) -> Option<(u64, SystemTime)> {
    let meta = std::fs::metadata(path).ok()?;
    Some((meta.len(), meta.modified().ok()?))
}

#[derive(Default)]
struct Scratch {
    raw: Vec<u8>,
    tmp: Vec<u8>,
}

fn repack_entry(
    ctx: &mut Context,
    entry: &Entry,
    disk: &[u8],
    scratch: &mut Scratch,
    generation: u64,
) -> Option<usize> {
    let Scratch { raw, tmp } = scratch;
    if raw.len() < entry.raw_len {
        raw.resize(entry.raw_len, 0);
    }
    let raw = raw.get_mut(..entry.raw_len)?;
    // SAFETY: the decoded size is checked before passing any bytes to the encoder.
    let decoded = unsafe { ZSTD_decompress(raw.as_mut_ptr().cast(), raw.len(), disk.as_ptr().cast(), disk.len()) };
    // SAFETY: decoded is the status returned by libzstd.
    if unsafe { ZSTD_isError(decoded) } != 0 || decoded != raw.len() || QUEUE.cancelled(generation) {
        return None;
    }
    let key = CacheKey::compute(raw);
    if let Some(key) = key
        && let Some(frame) = cache::lookup(key, true)
    {
        if disk.len() < frame.len() {
            cache::insert(key, disk, true);
        }
        if disk.len() <= frame.len() {
            return None;
        }
        tmp.clear();
        tmp.extend_from_slice(&frame);
        return Some(frame.len());
    }
    // SAFETY: pure size calculation.
    let bound = unsafe { ZSTD_compressBound(raw.len()) };
    if tmp.len() < bound {
        tmp.resize(bound, 0);
    }
    let tmp = tmp.get_mut(..bound)?;
    let written = ctx.stream(raw, tmp, || QUEUE.cancelled(generation))?;
    if QUEUE.cancelled(generation) {
        return None;
    }
    if let Some(key) = key {
        let candidate = if written < disk.len() {
            tmp.get(..written)?
        } else {
            disk
        };
        cache::insert(key, candidate, true);
    }
    (written < disk.len()).then_some(written)
}

fn repack_file(task: &Task, generation: u64) {
    let path = &task.path;
    let start = Instant::now();
    let Some(stamp_before) = read_stamp(path) else {
        return;
    };
    let Ok(archive) = std::fs::read(path) else {
        return;
    };
    if let Some(out) = repack_archive(task.level, generation, &archive) {
        replace_atomically(path, stamp_before, generation, &archive, &out, start);
    }
}

fn repack_archive(level: i32, generation: u64, archive: &[u8]) -> Option<Vec<u8>> {
    let (header, mut entries) = lspk::parse(archive)?;
    // Keep a full history per file. Independent encoders can stop after a block instead of draining queued jobs.
    let mut work: Vec<_> = entries
        .iter_mut()
        .filter(|e| e.method == 3 && e.raw_len >= cache::MIN_CACHE_SRC_BYTES)
        .collect();
    work.sort_unstable_by_key(|e| core::cmp::Reverse(e.raw_len));
    let cpus = std::thread::available_parallelism().map_or(2, std::num::NonZero::get);
    let workers = work.len().min((cpus / 2).clamp(1, 6));
    let pending = Mutex::new(work.into_iter());
    std::thread::scope(|scope| {
        for _ in 0..workers {
            // hot: scoped, so it ends before the repack thread does.
            let worker = std::thread::Builder::new()
                .name("FasterSaving-encode".to_owned())
                .spawn_scoped(scope, || {
                    // SAFETY: changes only this encoder's priority.
                    unsafe {
                        let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_BELOW_NORMAL);
                    }
                    let Some(mut ctx) = Context::repack(level) else {
                        return;
                    };
                    let mut scratch = Scratch::default();
                    while !QUEUE.cancelled(generation) {
                        let Some(entry) = pending.lock().unwrap_or_else(PoisonError::into_inner).next() else {
                            return;
                        };
                        let Some(disk) = archive.get(entry.offset..entry.offset.saturating_add(entry.disk_len)) else {
                            return;
                        };
                        if let Some(len) = repack_entry(&mut ctx, entry, disk, &mut scratch, generation) {
                            entry.packed = scratch.tmp.get(..len).map(<[u8]>::to_vec);
                        }
                    }
                });
            if let Err(err) = worker {
                log::line(format_args!("repack: encoder unavailable ({err})"));
                break;
            }
        }
    });
    drop(pending);
    let mut out = Vec::with_capacity(archive.len());
    out.extend_from_slice(&header);
    // The package digest follows physical offsets, not the independent file-list order.
    let mut physical: Vec<_> = entries.iter().enumerate().collect();
    physical.sort_by_key(|(_, entry)| entry.offset);
    let mut new_records = vec![[0_u8; lspk::ENTRY_LEN]; entries.len()];
    let mut saved_bytes = 0_usize;
    for (index, entry) in physical {
        if QUEUE.cancelled(generation) {
            return None;
        }
        let disk_slice = archive.get(entry.offset..entry.offset.checked_add(entry.disk_len)?)?;

        let payload = entry.packed.as_deref().unwrap_or(disk_slice);
        saved_bytes = saved_bytes.saturating_add(disk_slice.len().saturating_sub(payload.len()));
        let offset = lspk::push_payload(&mut out, payload);
        *new_records.get_mut(index)? = entry.moved(offset, payload.len())?;
    }

    if saved_bytes <= 1024 {
        return None;
    }
    lspk::finish(&mut out, &new_records)?;
    (out.len() < archive.len()).then_some(out)
}

fn replace_atomically(
    path: &Path,
    stamp_before: (u64, SystemTime),
    generation: u64,
    archive: &[u8],
    out: &[u8],
    start: Instant,
) {
    if QUEUE.cancelled(generation) || read_stamp(path) != Some(stamp_before) {
        return;
    }
    let tmp_path = path.with_extension(format!("lsv.{}.{}.fs_tmp", std::process::id(), generation));
    let Ok(mut file) = std::fs::File::create_new(&tmp_path) else {
        log::line(format_args!("repack: cannot create temporary file"));
        return;
    };
    let result = file.write_all(out).and_then(|()| file.sync_all());
    drop(file);
    if let Err(err) = result {
        let _ = std::fs::remove_file(&tmp_path);
        log::line(format_args!("repack: temp write failed ({err})"));
        return;
    }
    // The last stamp check and the rename exclude a new save. The slow sync does not.
    let renamed = QUEUE.commit(generation, || {
        (read_stamp(path) == Some(stamp_before)).then(|| std::fs::rename(&tmp_path, path))
    });
    let Some(renamed) = renamed.flatten() else {
        let _ = std::fs::remove_file(&tmp_path);
        return;
    };
    let saved_tenths = archive
        .len()
        .saturating_sub(out.len())
        .saturating_mul(1000)
        .checked_div(archive.len())
        .unwrap_or(0);
    match renamed {
        Ok(()) => log::line(format_args!(
            "repack: {} -> {} bytes ({}.{}% saved) in {:.1} s",
            archive.len(),
            out.len(),
            saved_tenths / 10,
            saved_tenths % 10,
            start.elapsed().as_secs_f64(),
        )),
        Err(err) => {
            let _ = std::fs::remove_file(&tmp_path);
            log::line(format_args!("repack: replace failed ({err})"));
        }
    }
}

/// Tests share the queue and the hash worker, as one save does.
#[cfg(test)]
pub(crate) static ONE_SAVE: Mutex<()> = Mutex::new(());

#[cfg(test)]
mod tests {
    use super::*;
    use md5::{Digest, Md5};

    #[test]
    fn repack_preserves_physical_digest_and_unsorted_file_list() {
        let _one = ONE_SAVE.lock();
        let raw = vec![b'A'; 128 * 1024];
        let mut md5 = Md5::new();
        md5.update(&raw);
        md5.update(b"B");
        let digest = <[u8; 16]>::from(md5.finalize()).map(|b| b.wrapping_add(1));
        let mut archive = Vec::from(*b"LSPK");
        archive.extend_from_slice(&18_u32.to_le_bytes());
        archive.resize(22, 0);
        archive.extend_from_slice(&digest);
        archive.extend_from_slice(&1_u16.to_le_bytes());
        // One uncompressed final block in a standard Zstd frame. Repacking must move B.
        archive.extend_from_slice(&[0x28, 0xb5, 0x2f, 0xfd, 0xa0, 0, 0, 2, 0, 1, 0, 16]);
        archive.extend_from_slice(&raw);
        let disk_len = u32::try_from(archive.len() - lspk::HEADER_LEN).expect("size");
        archive.resize(lspk::HEADER_LEN + 128 * 1024 + 64, 0xad);
        let b_offset = archive.len() as u64;
        archive.push(b'B');
        let mut records = Vec::new();
        for (name, opf, len, decoded) in [
            (b'B', b_offset, 1_u32, 0_u32),
            (b'A', 0x28 | (3_u64 << 56), disk_len, 128 * 1024),
        ] {
            let mut record = [0; lspk::ENTRY_LEN];
            record[0] = name;
            record[256..264].copy_from_slice(&opf.to_le_bytes());
            record[264..268].copy_from_slice(&len.to_le_bytes());
            record[268..272].copy_from_slice(&decoded.to_le_bytes());
            records.push(record);
        }
        lspk::finish(&mut archive, &records).expect("file list");
        let out = repack_archive(3, cancel(), &archive).expect("repack");
        let (header, entries) = lspk::parse(&out).expect("repacked list");
        let [b, a] = entries.as_slice() else { unreachable!() };
        assert_eq!(b.record.first(), Some(&b'B'));
        assert_eq!(a.record.first(), Some(&b'A'));
        assert_eq!(a.offset, lspk::HEADER_LEN);
        assert!(a.offset < b.offset && (b.offset as u64) < b_offset);
        let packed = out.get(a.offset..a.offset + a.disk_len).expect("payload");
        let mut decoded = vec![0_u8; a.raw_len];
        // SAFETY: both slices are bounded by the parsed record and decoded capacity.
        let n = unsafe {
            ZSTD_decompress(
                decoded.as_mut_ptr().cast(),
                decoded.len(),
                packed.as_ptr().cast(),
                packed.len(),
            )
        };
        assert_eq!(n, raw.len());
        let mut actual = Md5::new();
        actual.update(&decoded);
        actual.update(out.get(b.offset..b.offset + b.disk_len).expect("second payload"));
        assert_eq!(<[u8; 16]>::from(actual.finalize()).map(|v| v.wrapping_add(1)), digest);
        assert_eq!(header.get(22..38), Some(digest.as_slice()));
    }

    #[test]
    fn streamed_frame_can_be_cancelled_and_restarted() {
        let input = vec![0x43; 2 * 1024 * 1024];
        let mut dst = vec![0; input.len()];
        let mut ctx = Context::new(3, 2).expect("ctx");
        let checks = std::cell::Cell::new(0_u32);
        assert_eq!(
            ctx.stream(&input, &mut dst, || {
                checks.set(checks.get().saturating_add(1));
                checks.get() > 3
            }),
            None
        );
        let len = ctx.stream(&input, &mut dst, || false).expect("complete frame");
        let mut raw = vec![0; input.len()];
        // SAFETY: both vectors are valid and the encoder returned len bytes.
        let n = unsafe { ZSTD_decompress(raw.as_mut_ptr().cast(), raw.len(), dst.as_ptr().cast(), len) };
        assert_eq!(n, input.len());
        assert_eq!(raw, input);
    }
}
