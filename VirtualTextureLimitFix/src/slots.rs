//! Gives the virtual texture files of all mods a few slots together.
//!
//! The game can have 64 of these files open: its shaders store the slot in 6 bits. It opens one for every mod while the
//! mods load. This module postpones those calls until the first texture loads. Then it merges the files in memory, opens
//! the merged files, and gives their names to the textures that ask for a file of a mod.
//!
//! Files must not open later than that: the game would wait for its texture streaming, which waits for the game.

use core::slice;
use std::{
    collections::{HashMap, HashSet},
    mem, ptr,
    sync::{
        Arc, Mutex, OnceLock, PoisonError,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    time::Instant,
};

use mod_core::gts;

use crate::{Game, files, function, log, patch};

/// What the game returns if it cannot open the file.
const NO_SLOT: i8 = -1;
/// The arguments of the postponed call, the same for every mod.
const LAYERS: u32 = 3;
const CHUNKED: u8 = 0;
static COMPACT_MERGING: AtomicBool = AtomicBool::new(true);

/// Enables or disables 2D compact merging (defaults to enabled; false falls back to 1D only).
pub(crate) fn set_compact_merging(enabled: bool) {
    COMPACT_MERGING.store(enabled, Ordering::Relaxed);
}

/// The game's string: up to 15 bytes in place, otherwise a pointer.
#[repr(C)]
pub(crate) struct GameString {
    text: [u8; 16],
    length: u32,
    capacity: u32,
}
const _: () = assert!(size_of::<GameString>() == 0x18);

type Open = unsafe extern "system" fn(manager: usize, layers: u32, path: &GameString, chunked: u8) -> i8;
type Close = unsafe extern "system" fn(manager: usize, unused: usize, path: &GameString);

/// Writes the text of a name to `text` and returns `text`.
type ReadName = unsafe extern "system" fn(name: usize, text: *mut Text) -> *mut Text;

/// The text of a name. It also ends with a zero.
#[repr(C)]
struct Text {
    start: *const u8,
    length: u32,
}
const _: () = assert!(size_of::<Text>() == 0x10);

/// From the name of a texture to the name of its file, in a texture resource.
const FILE_NAME: usize = 4;

struct Functions {
    open: Open,
    close: Close,
    name: ReadName,
}

/// What the game would find in a merged file without this mod.
struct Original {
    /// The first texture of the mod's own file, with a zero at the end.
    first: String,
    /// All textures of the merged file.
    names: Arc<HashSet<String>>,
}

#[derive(Default)]
struct Files {
    /// Files of mods that loaded after the last merge.
    waiting: Vec<String>,
    /// The path of the merged file for the [`key`] of a mod's file. Merged files stay open until the game exits.
    merged: HashMap<String, String>,
    count: usize,
}

static FUNCTIONS: OnceLock<Functions> = OnceLock::new();
/// Held while the game opens the files, so that other textures wait for them, as they do for the game's own lock.
static FILES: Mutex<Option<Files>> = Mutex::new(None);
/// By the lower-case name of the mod's file, without folder and extension. Entries are never freed.
/// Never call the game with this lock: the game holds a lock of its own when it asks for a name.
static ORIGINALS: Mutex<Option<HashMap<String, &'static Original>>> = Mutex::new(None);

impl GameString {
    /// Borrows `text`. The game copies what it keeps.
    fn of(text: &[u8]) -> Option<Self> {
        let length = u32::try_from(text.len()).ok()?;
        let mut value = Self {
            text: [0; 16],
            length,
            capacity: length.max(15),
        };
        if text.len() > 15 {
            *value.text.first_chunk_mut()? = (text.as_ptr() as usize).to_le_bytes();
        } else {
            value.text.get_mut(..text.len())?.copy_from_slice(text);
        }
        Some(value)
    }

    fn bytes(&self) -> &[u8] {
        let start = if self.capacity > 15 {
            usize::from_le_bytes(self.text.first_chunk().copied().unwrap_or_default()) as *const u8
        } else {
            self.text.as_ptr()
        };
        // SAFETY: the game's string owns `length` bytes at `start` during the call.
        unsafe { slice::from_raw_parts(start, self.length as usize) }
    }
}

/// The same text for every spelling of a path.
fn key(path: &str) -> String {
    path.replace('\\', "/").to_ascii_lowercase()
}

/// The name of a file without folder and extension.
fn stem(path: &str) -> String {
    let path = key(path);
    let name = path.rsplit('/').next().unwrap_or_default();
    name.strip_suffix(".gts").unwrap_or(name).to_owned()
}

fn text(path: &GameString) -> String {
    String::from_utf8_lossy(path.bytes()).into_owned()
}

/// Splits the path of a mod's file into the folder that contains `Generated`, and the folders from there to the file.
fn split(path: &str) -> Option<(&str, &str)> {
    let start = key(path).rfind("/generated/")?.checked_add(1)?;
    let end = path.rfind(['/', '\\'])?.checked_add(1)?;
    Some((path.get(..start)?, path.get(start..end)?))
}

fn read(path: &str) -> Result<gts::Source, &'static str> {
    let (_, folder) = split(path).ok_or("it is in another folder")?;
    files::with(path, |read| gts::Source::read(folder, read)).ok_or("cannot open it")?
}

fn open(game: &Functions, manager: usize, path: &str) -> bool {
    let slot = GameString::of(path.as_bytes()).map_or(NO_SLOT, |path| {
        // SAFETY: the postponed call of the game, with its own arguments.
        unsafe { (game.open)(manager, LAYERS, &path, CHUNKED) }
    });
    if slot == NO_SLOT {
        log::line(format_args!(
            "failed to open VT file: damaged or unreadable, or the game already uses all 64 VT slots: {path}"
        ));
    }
    slot != NO_SLOT
}

fn next_merged(files: &mut Files) -> (u64, String) {
    files.count = files.count.wrapping_add(1);
    let merge_id = u64::try_from(files.count).unwrap_or(u64::MAX);
    (merge_id, format!("VirtualTextureLimitFix_{}.gts", files.count))
}

#[allow(
    clippy::too_many_arguments,
    reason = "registration needs the game hooks, file table, source group, path, contents and page"
)]
fn open_merged_contents(
    game: &Functions,
    manager: usize,
    files: &mut Files,
    group: &[(&String, &gts::Source)],
    root: &str,
    name: &str,
    contents: Vec<u8>,
    generated_page: Option<(String, Vec<u8>)>,
) -> bool {
    if let Some((page_name, page_bytes)) = generated_page {
        files::add(page_name, page_bytes);
    }
    let path = format!("{root}{name}");
    files::add(name.to_owned(), contents);
    if !open(game, manager, &path) {
        return false;
    }
    let names = group.iter().flat_map(|(_, source)| source.names());
    let names = Arc::new(names.map(str::to_owned).collect::<HashSet<_>>());
    let mut originals = ORIGINALS.lock().unwrap_or_else(PoisonError::into_inner);
    let originals = originals.get_or_insert_default();
    for (path_of_mod, source) in group {
        files.merged.insert(key(path_of_mod), path.clone());
        if let Some(first) = source.names().next() {
            let (first, names) = (format!("{first}\0"), Arc::clone(&names));
            originals.insert(stem(path_of_mod), Box::leak(Box::new(Original { first, names })));
        }
    }
    true
}

/// Merges and opens the files of one group. Returns false if they must be opened one by one.
fn open_merged(game: &Functions, manager: usize, files: &mut Files, group: &[(&String, &gts::Source)]) -> bool {
    // A single file gains nothing.
    let [(first, _), _, ..] = group else {
        return false;
    };
    let sources: Vec<_> = group.iter().map(|(_, source)| *source).collect();
    let merged = gts::merge(&sources);
    let (Some((root, _)), Ok(contents)) = (split(first), merged) else {
        log::line(format_args!("could not merge {} files", group.len()));
        return false;
    };
    let (_, name) = next_merged(files);
    open_merged_contents(game, manager, files, group, root, &name, contents, None)
}

fn source_pages_available(path: &str, source: &gts::Source, checked: &mut HashMap<String, bool>) -> bool {
    let Some((root, _)) = split(path) else {
        return false;
    };
    let mut header = [0_u8; 4];
    gts::se2d::page_files(source).iter().all(|name| {
        let full_path = format!("{root}{name}");
        if let Some(&ok) = checked.get(&full_path) {
            return ok;
        }
        let ok = files::FileHandle::open(&full_path).is_some_and(|mut handle| handle.read_into(0, &mut header));
        checked.insert(full_path, ok);
        ok
    })
}

enum PoolJob {
    Pass1 {
        work: Arc<gts::se2d::LevelPass1>,
        start: usize,
        end: usize,
    },
    Pass2 {
        work: Arc<gts::se2d::LevelPass2>,
        start: usize,
        end: usize,
    },
}

type EncodedBatch = Vec<gts::se2d::EncodedTile>;

enum PoolResult {
    Pass1(usize, Result<Vec<Vec<u8>>, String>),
    Pass2(Result<EncodedBatch, String>),
}

/// Persistent worker pool living inside one `std::thread::scope` across all 2D levels and bins.
pub(crate) struct MergePool {
    max_threads: usize,
    workers: Vec<mpsc::Sender<PoolJob>>,
    results: mpsc::Receiver<PoolResult>,
    main_scratch: gts::se2d::WorkerScratch,
}

impl MergePool {
    /// Merges one 2D bin using the pool's persistent worker threads and cached range reads.
    pub(crate) fn merge_bin_ranges(
        &mut self,
        sources: &[gts::Source],
        members: &[(usize, u32, u32)],
        width: u32,
        height: u32,
        merge_id: u64,
        mut read_into: impl FnMut(&str, u64, &mut [u8]) -> Result<(), String>,
    ) -> Result<gts::se2d::Output, String> {
        let mut merger = gts::se2d::BinMerger::new(sources, members, width, height, merge_id, self.max_threads)?;
        for level in 1..merger.level_count() {
            let Some(pass1) = merger.prepare_level(level, &mut read_into)? else {
                continue;
            };
            let n = pass1.tile_count();
            let thread_count = pass1.thread_count().min(self.max_threads);
            let (pass1, curr_tiles) = self.run_pass1(pass1, n, thread_count)?;
            let pass2 = merger.start_pass2(level, pass1, curr_tiles);
            let (pass2, batches) = self.run_pass2(pass2, n, thread_count)?;
            merger.commit_level(level, pass2, batches)?;
        }
        merger.finish()
    }

    fn run_pass1(
        &mut self,
        pass1: gts::se2d::LevelPass1,
        n: usize,
        thread_count: usize,
    ) -> Result<(gts::se2d::LevelPass1, Vec<Vec<u8>>), String> {
        if thread_count <= 1 || self.workers.is_empty() {
            let tiles = pass1.run_shard(0, n, &mut self.main_scratch)?;
            return Ok((pass1, tiles));
        }
        let chunk_tiles = n.div_ceil(thread_count);
        let work = Arc::new(pass1);
        let mut dispatched = 0_usize;
        for (idx, tx) in self.workers.iter().take(thread_count.saturating_sub(1)).enumerate() {
            let tid = idx.saturating_add(1);
            let start = tid.saturating_mul(chunk_tiles);
            if start >= n {
                break;
            }
            let end = start.saturating_add(chunk_tiles).min(n);
            if tx
                .send(PoolJob::Pass1 {
                    work: Arc::clone(&work),
                    start,
                    end,
                })
                .is_err()
            {
                for _ in 0..dispatched {
                    let _ = self.results.recv();
                }
                return Err("merge worker disconnected".to_owned());
            }
            dispatched = dispatched.saturating_add(1);
        }
        let first_res = work.run_shard(0, chunk_tiles.min(n), &mut self.main_scratch);
        let mut ordered: Vec<Option<Vec<Vec<u8>>>> = vec![None; dispatched.saturating_add(1)];
        let mut first_err: Option<String> = None;
        match first_res {
            Ok(tiles) => {
                if let Some(slot) = ordered.first_mut() {
                    *slot = Some(tiles);
                }
            }
            Err(error) => first_err = Some(error),
        }
        for _ in 0..dispatched {
            match self.results.recv() {
                Ok(PoolResult::Pass1(tid, Ok(tiles))) => {
                    if let Some(slot) = ordered.get_mut(tid) {
                        *slot = Some(tiles);
                    }
                }
                Ok(PoolResult::Pass1(_, Err(error))) => {
                    if first_err.is_none() {
                        first_err = Some(error);
                    }
                }
                Ok(PoolResult::Pass2(_)) | Err(_) => {
                    if first_err.is_none() {
                        first_err = Some("merge worker failed".to_owned());
                    }
                }
            }
        }
        if let Some(error) = first_err {
            return Err(error);
        }
        let pass1 = Arc::into_inner(work).ok_or_else(|| "pass1 worker reference leaked".to_owned())?;
        let mut all = Vec::with_capacity(n);
        for chunk in ordered {
            all.extend(chunk.ok_or_else(|| "missing pass1 shard".to_owned())?);
        }
        Ok((pass1, all))
    }

    fn run_pass2(
        &mut self,
        pass2: gts::se2d::LevelPass2,
        n: usize,
        thread_count: usize,
    ) -> Result<(gts::se2d::LevelPass2, Vec<EncodedBatch>), String> {
        if thread_count <= 1 || self.workers.is_empty() {
            let batch = pass2.run_shard(0, n, &mut self.main_scratch)?;
            return Ok((pass2, vec![batch]));
        }
        let chunk_tiles = n.div_ceil(thread_count);
        let work = Arc::new(pass2);
        let mut dispatched = 0_usize;
        for (idx, tx) in self.workers.iter().take(thread_count.saturating_sub(1)).enumerate() {
            let tid = idx.saturating_add(1);
            let start = tid.saturating_mul(chunk_tiles);
            if start >= n {
                break;
            }
            let end = start.saturating_add(chunk_tiles).min(n);
            if tx
                .send(PoolJob::Pass2 {
                    work: Arc::clone(&work),
                    start,
                    end,
                })
                .is_err()
            {
                for _ in 0..dispatched {
                    let _ = self.results.recv();
                }
                return Err("merge worker disconnected".to_owned());
            }
            dispatched = dispatched.saturating_add(1);
        }
        let first_res = work.run_shard(0, chunk_tiles.min(n), &mut self.main_scratch);
        let mut batches = Vec::with_capacity(dispatched.saturating_add(1));
        let mut first_err: Option<String> = None;
        match first_res {
            Ok(batch) => batches.push(batch),
            Err(error) => first_err = Some(error),
        }
        for _ in 0..dispatched {
            match self.results.recv() {
                Ok(PoolResult::Pass2(Ok(batch))) => batches.push(batch),
                Ok(PoolResult::Pass2(Err(error))) => {
                    if first_err.is_none() {
                        first_err = Some(error);
                    }
                }
                Ok(PoolResult::Pass1(..)) | Err(_) => {
                    if first_err.is_none() {
                        first_err = Some("merge worker failed".to_owned());
                    }
                }
            }
        }
        if let Some(error) = first_err {
            return Err(error);
        }
        let pass2 = Arc::into_inner(work).ok_or_else(|| "pass2 worker reference leaked".to_owned())?;
        Ok((pass2, batches))
    }
}

/// Default worker count for 2D mip generation.
pub(crate) fn default_merge_threads() -> usize {
    std::thread::available_parallelism()
        .map_or(1, std::num::NonZeroUsize::get)
        .min(12)
}

/// Runs `f` with a persistent scoped worker pool reused across all 2D bins and mip levels.
pub(crate) fn with_merge_pool<R>(max_threads: usize, f: impl FnOnce(&mut MergePool) -> R) -> R {
    let max_threads = max_threads.max(1);
    let worker_count = max_threads.saturating_sub(1);
    std::thread::scope(|scope| {
        let (res_tx, res_rx) = mpsc::channel();
        let mut workers = Vec::with_capacity(worker_count);
        for tid in 1..=worker_count {
            let (job_tx, job_rx) = mpsc::channel::<PoolJob>();
            let tx = res_tx.clone();
            scope.spawn(move || {
                let mut scratch = gts::se2d::WorkerScratch::new();
                while let Ok(job) = job_rx.recv() {
                    let result = match job {
                        PoolJob::Pass1 { work, start, end } => {
                            let res = work.run_shard(start, end, &mut scratch);
                            drop(work);
                            PoolResult::Pass1(tid, res)
                        }
                        PoolJob::Pass2 { work, start, end } => {
                            let res = work.run_shard(start, end, &mut scratch);
                            drop(work);
                            PoolResult::Pass2(res)
                        }
                    };
                    if tx.send(result).is_err() {
                        break;
                    }
                }
            });
            workers.push(job_tx);
        }
        drop(res_tx);
        let mut pool = MergePool {
            max_threads,
            workers,
            results: res_rx,
            main_scratch: gts::se2d::WorkerScratch::new(),
        };
        let out = f(&mut pool);
        drop(pool);
        out
    })
}

#[allow(
    clippy::too_many_arguments,
    reason = "2D bin opener updates shared slot state and merge pool"
)]
fn open_2d_bin(
    game: &Functions,
    manager: usize,
    files: &mut Files,
    paths: &[String],
    sources: &[gts::Source],
    bin: &gts::se2d::Bin,
    pool: &mut MergePool,
    merged_2d: &mut [bool],
) -> bool {
    if bin.members.len() < 2 {
        return false;
    }
    let Some(&(first_index, _, _)) = bin.members.first() else {
        return false;
    };
    let Some(first_path) = paths.get(first_index) else {
        return false;
    };
    let Some((root, _)) = split(first_path) else {
        return false;
    };
    let mut group = Vec::with_capacity(bin.members.len());
    for &(index, _, _) in &bin.members {
        let (Some(path), Some(source)) = (paths.get(index), sources.get(index)) else {
            return false;
        };
        group.push((path, source));
    }
    let (merge_id, name) = next_merged(files);
    // Keep page handles scoped to this bin and closed before Granite opens the merged file.
    let result = {
        let mut page_handles: HashMap<String, files::FileHandle> = HashMap::new();
        pool.merge_bin_ranges(
            sources,
            &bin.members,
            bin.width,
            bin.height,
            merge_id,
            |page_name, offset, buf| {
                let full_path = format!("{root}{page_name}");
                if !page_handles.contains_key(&full_path) {
                    let handle = files::FileHandle::open(&full_path)
                        .ok_or_else(|| format!("missing page file '{page_name}'"))?;
                    page_handles.insert(full_path.clone(), handle);
                }
                let handle = page_handles
                    .get_mut(&full_path)
                    .ok_or("page handle missing after insert")?;
                if handle.read_into(offset, buf) {
                    Ok(())
                } else {
                    Err(format!("short read on page file '{page_name}'"))
                }
            },
        )
    };
    let (opened, generated_tiles) = match result {
        Ok(output) => (
            open_merged_contents(
                game,
                manager,
                files,
                &group,
                root,
                &name,
                output.gts,
                output.generated_page,
            ),
            output.generated_tiles,
        ),
        Err(error) => {
            log::line(format_args!(
                "2D merge failed, using 1D for {} files: {error}",
                group.len()
            ));
            (false, 0)
        }
    };
    if !opened {
        return false;
    }
    for &(index, _, _) in &bin.members {
        if let Some(flag) = merged_2d.get_mut(index) {
            *flag = true;
        }
    }
    log::line(format_args!(
        "2D bin: {} files, {generated_tiles} generated mips, {}x{}",
        group.len(),
        bin.width,
        bin.height
    ));
    true
}

fn open_2d(
    game: &Functions,
    manager: usize,
    files: &mut Files,
    paths: &[String],
    sources: &[gts::Source],
    merged_2d: &mut [bool],
) -> usize {
    let mut checked: HashMap<String, bool> = HashMap::new();
    let usable: Vec<bool> = paths
        .iter()
        .zip(sources)
        .map(|(path, source)| source_pages_available(path, source, &mut checked))
        .collect();
    let bins = gts::se2d::plan(sources, &usable);
    log::line(format_args!(
        "2D plan: {} bins for {} usable files",
        bins.len(),
        usable.iter().filter(|&&usable| usable).count()
    ));
    if !bins.iter().any(|bin| bin.members.len() >= 2) {
        return 0;
    }
    with_merge_pool(default_merge_threads(), |pool| {
        bins.iter()
            .filter(|bin| open_2d_bin(game, manager, files, paths, sources, bin, pool, merged_2d))
            .count()
    })
}

fn open_waiting(game: &Functions, manager: usize, files: &mut Files) {
    let start = Instant::now();
    let (mut paths, mut sources, mut slots) = (Vec::new(), Vec::new(), 0_usize);
    let waiting = mem::take(&mut files.waiting);
    let total = waiting.len();
    for path in waiting {
        match read(&path) {
            Ok(source) => {
                paths.push(path);
                sources.push(source);
            }
            Err(error) => {
                log::line(format_args!("not merged, {error}: {path}"));
                slots = slots.wrapping_add(usize::from(open(game, manager, &path)));
            }
        }
    }
    let mut merged_2d = vec![false; sources.len()];
    if COMPACT_MERGING.load(Ordering::Relaxed) {
        slots = slots.wrapping_add(open_2d(game, manager, files, &paths, &sources, &mut merged_2d));
    }
    let mut leftover_paths = Vec::new();
    let mut leftover_sources = Vec::new();
    for ((path, source), was_merged) in paths.into_iter().zip(sources).zip(merged_2d) {
        if !was_merged {
            leftover_paths.push(path);
            leftover_sources.push(source);
        }
    }
    for group in gts::groups(&leftover_sources) {
        let group: Vec<_> = group
            .iter()
            .filter_map(|&i| Some((leftover_paths.get(i)?, leftover_sources.get(i)?)))
            .collect();
        if open_merged(game, manager, files, &group) {
            slots = slots.wrapping_add(1);
        } else {
            for (path, _) in group {
                slots = slots.wrapping_add(usize::from(open(game, manager, path)));
            }
        }
    }
    let time = start.elapsed().as_millis();
    log::line(format_args!("{total} mod files use {slots} slots ({time} ms)"));
}

/// Replaces the open call that runs for each mod while it loads. The game ignores the result.
unsafe extern "system" fn preload(_: usize, _: u32, path: &GameString, _: u8) -> i8 {
    let mut files = FILES.lock().unwrap_or_else(PoisonError::into_inner);
    let files = files.get_or_insert_default();
    let path = text(path);
    if !files.merged.contains_key(&key(&path)) {
        files.waiting.push(path);
    }
    NO_SLOT
}

/// Replaces the open call of a texture. The first one after mods loaded opens their files.
unsafe extern "system" fn texture(manager: usize, layers: u32, path: &GameString, chunked: u8) -> i8 {
    let Some(game) = FUNCTIONS.get() else {
        return NO_SLOT;
    };
    let merged = {
        let mut files = FILES.lock().unwrap_or_else(PoisonError::into_inner);
        let files = files.get_or_insert_default();
        if !files.waiting.is_empty() {
            open_waiting(game, manager, files);
        }
        files.merged.get(&key(&text(path))).cloned()
    };
    let merged = merged.as_ref().and_then(|path| GameString::of(path.as_bytes()));
    // SAFETY: the original call, with the file that has the texture now.
    unsafe { (game.open)(manager, layers, merged.as_ref().unwrap_or(path), chunked) }
}

/// Replaces the close call of a texture.
unsafe extern "system" fn texture_close(manager: usize, unused: usize, path: &GameString) {
    let merged = {
        let mut files = FILES.lock().unwrap_or_else(PoisonError::into_inner);
        files.get_or_insert_default().merged.get(&key(&text(path))).cloned()
    };
    let merged = merged.as_ref().and_then(|path| GameString::of(path.as_bytes()));
    if let Some(game) = FUNCTIONS.get() {
        // SAFETY: the original call, with the file that `texture` opened.
        unsafe { (game.close)(manager, unused, merged.as_ref().unwrap_or(path)) };
    }
}

/// Replaces the close call that runs for each mod when it is unloaded. The game crashes if the file is not open.
unsafe extern "system" fn unload(manager: usize, unused: usize, path: &GameString) {
    let name = text(path);
    let closed = {
        let mut files = FILES.lock().unwrap_or_else(PoisonError::into_inner);
        let files = files.get_or_insert_default();
        let before = files.waiting.len();
        files.waiting.retain(|waiting| *waiting != name);
        files.waiting.len() == before && !files.merged.contains_key(&key(&name))
    };
    if closed && let Some(game) = FUNCTIONS.get() {
        // SAFETY: the original call.
        unsafe { (game.close)(manager, unused, path) };
    }
}

/// Replaces the calls that read a texture's name to find it in its file. If the file has no such texture, the game takes
/// the first one. In a merged file, that is one of another mod, so this gives the name of the first one of the mod's file.
unsafe extern "system" fn texture_name(name: usize, text: *mut Text) -> *mut Text {
    let Some(game) = FUNCTIONS.get() else {
        return text;
    };
    let read = |name| {
        let mut text = Text {
            start: ptr::null(),
            length: 0,
        };
        // SAFETY: both names are in the texture resource. Their text stays as long as the resource.
        let bytes = unsafe {
            (game.name)(name, &raw mut text);
            slice::from_raw_parts(text.start, text.length as usize)
        };
        String::from_utf8_lossy(bytes)
    };
    let file = read(name.wrapping_sub(FILE_NAME)).to_ascii_lowercase();
    let original = {
        let originals = ORIGINALS.lock().unwrap_or_else(PoisonError::into_inner);
        originals.as_ref().and_then(|files| files.get(&file).copied())
    };
    if let Some(original) = original
        && !original.names.contains(&*read(name))
        && let Ok(length) = u32::try_from(original.first.len().saturating_sub(1))
    {
        let start = original.first.as_ptr();
        // SAFETY: the game has room for the text there.
        unsafe { text.write(Text { start, length }) };
        return text;
    }
    // SAFETY: the original call.
    unsafe { (game.name)(name, text) }
}

pub(crate) fn install(game: &Game) -> Result<(), String> {
    let (open, close, name) = (game.at("open")?, game.at("close")?, game.at("string")?);
    let (preload, texture, texture_close, unload): (Open, Open, Close, Close) =
        (preload, texture, texture_close, unload);
    let texture_name: ReadName = texture_name;
    let mut calls = Vec::new();
    for (site, expected, replacement) in [
        ("preload_open", open, preload as usize),
        ("texture_open", open, texture as usize),
        ("texture_close", close, texture_close as usize),
        ("unload_close", close, unload as usize),
        ("draw_name", name, texture_name as usize),
        ("size_name", name, texture_name as usize),
    ] {
        calls.push(patch::Redirect {
            at: game.at(site)?,
            expected,
            replacement,
        });
    }
    // SAFETY: the addresses are the functions that the verified calls use.
    FUNCTIONS.get_or_init(|| unsafe {
        Functions {
            open: function!(open => Open),
            close: function!(close => Close),
            name: function!(name => ReadName),
        }
    });
    files::install(game)?;
    // SAFETY: the hooks have the signatures of the functions they replace, and the game has not loaded a mod yet.
    unsafe { patch::redirect(&calls) }.map_err(|error| error.to_string())
}

#[cfg(test)]
#[expect(clippy::arithmetic_side_effects, reason = "a wrong count must fail the test")]
mod tests {
    use super::*;
    use crate::files::fake;

    /// Paths and references of the open files, as in the game.
    static OPEN: Mutex<Vec<(String, u32)>> = Mutex::new(Vec::new());

    /// The stand-in for the game's 64 slots. As in the game, a closed file keeps its slot.
    const SLOTS: usize = 4;

    /// Opens only what the texture library can read.
    unsafe extern "system" fn game_open(_: usize, _: u32, path: &GameString, _: u8) -> i8 {
        let path = text(path);
        if fake::library_reads(&path, 0, 4).is_none() {
            return NO_SLOT;
        }
        let mut open = OPEN.lock().unwrap();
        let slot = open.iter().position(|(name, _)| *name == path).unwrap_or_else(|| {
            open.push((path, 0));
            open.len() - 1
        });
        if slot == SLOTS {
            open.pop();
            return NO_SLOT;
        }
        open[slot].1 += 1;
        i8::try_from(slot).unwrap()
    }

    unsafe extern "system" fn game_close(_: usize, _: usize, path: &GameString) {
        let mut open = OPEN.lock().unwrap();
        let file = open.iter_mut().find(|(name, _)| *name == text(path));
        file.expect("the game crashes on a file that is not open").1 -= 1;
    }

    /// The names of a texture resource: its file, then its texture.
    type Names = [u32; 2];
    const TEXTS: [&str; 6] = ["A\0", "b\0", "Odd\0", "a\0", "missing\0", "\0"];

    /// A name is a position in `TEXTS`.
    unsafe extern "system" fn game_name(name: usize, out: *mut Text) -> *mut Text {
        // SAFETY: the test passes names and room for a text.
        unsafe {
            let text = TEXTS[*(name as *const u32) as usize];
            out.write(Text {
                start: text.as_ptr(),
                length: u32::try_from(text.len() - 1).unwrap(),
            });
        }
        out
    }

    /// The name that the game looks for, read up to its zero.
    fn looked_up(names: &Names) -> String {
        let mut out = Text {
            start: ptr::null(),
            length: 0,
        };
        // SAFETY: the names and the text outlive the call, and every text ends with a zero.
        unsafe {
            let text = &*texture_name(ptr::from_ref(names) as usize + FILE_NAME, &raw mut out);
            let name = core::ffi::CStr::from_ptr(text.start.cast());
            assert_eq!(name.count_bytes(), text.length as usize);
            name.to_str().unwrap().to_owned()
        }
    }

    /// A real file format with one tile and the texture `name`, one letter long.
    fn small(name: u8) -> Vec<u8> {
        let mut file = include_bytes!("../core/tests/small.gts").to_vec();
        let at = file.windows(4).position(|part| part == b"NAME").unwrap();
        file[at + 8] = name;
        let pages = usize::try_from(u64::from_le_bytes(file[136..144].try_into().unwrap())).unwrap();
        file[pages + 512..pages + 516].copy_from_slice(&1_u32.to_le_bytes());
        file
    }

    /// A valid GTS with `width x height` empty levels so 1D keeps different heights apart while 2D packs them.
    fn small_sized(name: u8, width: u32, height: u32) -> Vec<u8> {
        let mut file = small(name);
        let levels = height.trailing_zeros() + 1;
        let mut table = Vec::new();
        for level in 0..levels {
            let (lw, lh) = (width >> level, height >> level);
            let off = u64::try_from(file.len()).unwrap();
            for _ in 0..(lw * lh * 3) {
                file.extend_from_slice(&u32::MAX.to_le_bytes());
            }
            table.extend_from_slice(&lw.to_le_bytes());
            table.extend_from_slice(&lh.to_le_bytes());
            table.extend_from_slice(&off.to_le_bytes());
        }
        let table_off = u64::try_from(file.len()).unwrap();
        file.extend_from_slice(&table);
        // at::LEVELS = 40 (u32 count + u64 offset); zero out flat/packed tables (68, 88).
        file[40..44].copy_from_slice(&levels.to_le_bytes());
        file[44..52].copy_from_slice(&table_off.to_le_bytes());
        file[68..72].copy_from_slice(&0_u32.to_le_bytes());
        file[88..92].copy_from_slice(&0_u32.to_le_bytes());
        file
    }

    /// The game keeps up to 15 bytes in the string itself, and longer text elsewhere.
    #[test]
    fn strings_have_the_layout_of_the_game() {
        for length in [0, 15, 16, 200] {
            let text = vec![b'x'; length];
            let string = GameString::of(&text).unwrap();
            assert_eq!(string.bytes(), text);
            assert_eq!(string.capacity > 15, length > 15);
        }
    }

    /// One test, because the hooks share the list of files.
    #[test]
    #[allow(clippy::too_many_lines, reason = "one test owns the shared hook state")]
    fn files_of_mods_share_a_slot() {
        const A: &str = "C:/Game/Data/Generated/Public/ModA/VirtualTextures/A.gts";
        const B: &str = "C:/Game/Data/Generated/Public/ModB/VirtualTextures/B.gts";
        const LATER: &str = "C:/Game/Data/Generated/Public/ModC/VirtualTextures/C.gts";
        const ODD: &str = "C:/Game/Data/Generated/Public/ModD/VirtualTextures/Odd.gts";
        const FULL: [&str; 2] = [
            "C:/Game/Data/Generated/Public/ModE/VirtualTextures/E.gts",
            "C:/Game/Data/Generated/Public/ModF/VirtualTextures/F.gts",
        ];
        const G: &str = "C:/Game/Data/Generated/Public/ModG/VirtualTextures/G.gts";
        const H: &str = "C:/Game/Data/Generated/Public/ModH/VirtualTextures/H.gts";
        const I: &str = "C:/Game/Data/Generated/Public/ModI/VirtualTextures/I.gts";
        const J: &str = "C:/Game/Data/Generated/Public/ModJ/VirtualTextures/J.gts";
        const K: &str = "C:/Game/Data/Generated/Public/ModK/VirtualTextures/K.gts";
        const L: &str = "C:/Game/Data/Generated/Public/ModL/VirtualTextures/L.gts";
        const GAME: &str = "Game.gts";
        const MERGED: &str = "C:/Game/Data/VirtualTextureLimitFix_1.gts";
        fake::install(vec![
            ("A.gts", small(b'a')),
            ("B.gts", small(b'b')),
            ("C.gts", small(b'c')),
            ("E.gts", small(b'e')),
            ("F.gts", small(b'f')),
            ("Odd.gts", b"GRPG, but not a file to merge".to_vec()),
            ("Game.gts", b"GRPG".to_vec()),
        ]);
        let _ = FUNCTIONS.set(Functions {
            open: game_open,
            close: game_close,
            name: game_name,
        });
        let call = |hook: Open, path: &str| {
            // SAFETY: the stand-ins ignore the manager.
            unsafe { hook(0, 3, &GameString::of(path.as_bytes()).unwrap(), 0) }
        };
        let close = |hook: Close, path: &str| {
            // SAFETY: as above.
            unsafe { hook(0, 0, &GameString::of(path.as_bytes()).unwrap()) };
        };
        let expect = |files: &[(&str, u32)]| {
            let files: Vec<_> = files.iter().map(|(name, n)| ((*name).to_owned(), *n)).collect();
            assert_eq!(*OPEN.lock().unwrap(), files);
            assert_eq!(fake::open_files(), 0);
        };

        for path in [A, ODD, B] {
            assert_eq!(call(preload, path), NO_SLOT);
        }
        expect(&[]);
        // The first texture opens all files. The odd one keeps its own slot.
        assert_eq!(call(texture, GAME), 2);
        expect(&[(ODD, 1), (MERGED, 1), (GAME, 1)]);
        // The game may spell the path in another way.
        assert_eq!(call(texture, &A.to_uppercase().replace('/', "\\")), 1);
        call(texture, B);
        call(texture, ODD);
        expect(&[(ODD, 2), (MERGED, 3), (GAME, 1)]);
        for path in [A, B, ODD, GAME] {
            close(texture_close, path);
        }
        expect(&[(ODD, 1), (MERGED, 1), (GAME, 0)]);

        // File A, B or the odd one, with the texture of A, a wrong name or an empty one.
        for (names, expected) in [
            ([0, 3], "a"),
            ([0, 4], "a"),
            ([1, 4], "b"),
            ([1, 5], "b"),
            ([2, 4], "missing"),
        ] {
            assert_eq!(looked_up(&names), expected);
        }

        let merged = fake::library_reads(MERGED, 0, 0xc0).unwrap();
        assert!(merged.starts_with(b"GRPG"));
        assert!(fake::library_reads(MERGED, 1 << 40, 4).is_none());

        // The merged file stays open when its mods unload and load again.
        for path in [A, B, ODD] {
            close(unload, path);
        }
        for path in [A, LATER, B] {
            call(preload, path);
        }
        close(unload, LATER);
        call(preload, LATER);
        call(texture, A);
        // A file alone gains nothing from a merge.
        let open = [(ODD, 0), (MERGED, 2), (GAME, 0), (LATER, 1)];
        expect(&open);

        // All slots are in use now. Only the textures of the new mods are missing.
        for path in FULL {
            call(preload, path);
        }
        for path in FULL {
            assert_eq!(call(texture, path), NO_SLOT);
        }
        expect(&open);
        assert_eq!(call(texture, A), 1);

        // Production 2D path loads original page files and registers one merged file.
        OPEN.lock().unwrap().clear();
        fake::install(vec![
            ("G.gts", small(b'g')),
            ("H.gts", small(b'h')),
            ("a.gtp", vec![0; 1024 * 1024]),
        ]);
        let paths = [G.to_owned(), H.to_owned()];
        let sources = [read(G).unwrap(), read(H).unwrap()];
        let mut merged = [false; 2];
        let mut files_guard = FILES.lock().unwrap_or_else(PoisonError::into_inner);
        let opened = open_2d(
            FUNCTIONS.get().unwrap(),
            0,
            files_guard.get_or_insert_default(),
            &paths,
            &sources,
            &mut merged,
        );
        assert_eq!(opened, 1);
        assert_eq!(merged, [true, true]);
        let open_now = OPEN.lock().unwrap().clone();
        assert_eq!(open_now.len(), 1);
        assert!(open_now[0].0.contains("VirtualTextureLimitFix_"));
        let files = files_guard.as_ref().unwrap();
        assert_eq!(files.merged.get(&key(G)), Some(&open_now[0].0));
        assert_eq!(files.merged.get(&key(H)), Some(&open_now[0].0));
        drop(files_guard);

        // A mod with missing pages is skipped by 2D and falls back to the 1D grouping.
        OPEN.lock().unwrap().clear();
        fake::install(vec![("I.gts", small(b'i')), ("J.gts", small(b'j'))]);
        for path in [I, J] {
            assert_eq!(call(preload, path), NO_SLOT);
        }
        set_compact_merging(true);
        let mut files_guard = FILES.lock().unwrap_or_else(PoisonError::into_inner);
        let files = files_guard.get_or_insert_default();
        open_waiting(FUNCTIONS.get().unwrap(), 0, files);
        let open_now = OPEN.lock().unwrap().clone();
        assert_eq!(open_now.len(), 1);
        assert_eq!(files.merged.get(&key(I)), Some(&open_now[0].0));
        assert_eq!(files.merged.get(&key(J)), Some(&open_now[0].0));
        drop(files_guard);

        // Opting out of compact_merging bypasses 2D even when pages are present: different heights stay separate in 1D.
        OPEN.lock().unwrap().clear();
        set_compact_merging(false);
        fake::install(vec![
            ("K.gts", small_sized(b'k', 1, 1)),
            ("L.gts", small_sized(b'l', 2, 2)),
            ("a.gtp", vec![0; 1024 * 1024]),
        ]);
        for path in [K, L] {
            assert_eq!(call(preload, path), NO_SLOT);
        }
        let mut files_guard = FILES.lock().unwrap_or_else(PoisonError::into_inner);
        let files = files_guard.get_or_insert_default();
        open_waiting(FUNCTIONS.get().unwrap(), 0, files);
        let open_1d = OPEN.lock().unwrap().clone();
        assert_eq!(open_1d.len(), 2);
        assert!(!files.merged.contains_key(&key(K)));
        assert!(!files.merged.contains_key(&key(L)));
        drop(files_guard);

        // With compact_merging enabled, the same 1x1 + 2x2 pair merges into one 2D slot.
        OPEN.lock().unwrap().clear();
        set_compact_merging(true);
        for path in [K, L] {
            assert_eq!(call(preload, path), NO_SLOT);
        }
        let mut files_guard = FILES.lock().unwrap_or_else(PoisonError::into_inner);
        let files = files_guard.get_or_insert_default();
        open_waiting(FUNCTIONS.get().unwrap(), 0, files);
        let open_2d_now = OPEN.lock().unwrap().clone();
        assert_eq!(open_2d_now.len(), 1);
        assert_eq!(files.merged.get(&key(K)), Some(&open_2d_now[0].0));
        assert_eq!(files.merged.get(&key(L)), Some(&open_2d_now[0].0));
        drop(files_guard);

        // Async reads of virtual files copy bytes, zero the operation and set status.
        files::add("VTFL2D_async.gtp".to_owned(), vec![1, 2, 3, 4, 5, 6, 7, 8]);
        let (bytes, status, zeroed) = fake::library_async_read("C:/Game/Data/VTFL2D_async.gtp", 2, 4).unwrap();
        assert_eq!(bytes, [3, 4, 5, 6]);
        assert_eq!(status, 0);
        assert!(zeroed);
        let (bytes, status, zeroed) = fake::library_async_read("C:/Game/Data/VTFL2D_async.gtp", 6, 4).unwrap();
        assert_eq!(bytes, [0; 4]);
        assert_eq!(status, 3);
        assert!(zeroed);
        fake::install(vec![("Async.gtp", vec![1, 2, 3, 4])]);
        let (calls, same) = fake::library_async_original("Async.gtp").unwrap();
        assert_eq!(calls, 1);
        assert!(same);
        let mut handle = files::FileHandle::open("Async.gtp").unwrap();
        let mut buf = [0_u8; 4];
        assert!(handle.read_into(0, &mut buf));
        assert_eq!(buf, [1, 2, 3, 4]);
        assert!(!handle.read_into(2, &mut buf));
        drop(handle);
        assert_eq!(fake::open_files(), 0);
    }
}
