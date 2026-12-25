//! Parses the styles of the other interface in the background, so that the first switch has less to do.
//!
//! The UI thread reads the files, at most one per frame, because the game's file provider may not be thread-safe. A
//! low-priority thread finds the files they include and parses the text. Building objects stays with the switch itself.

use core::{ffi::c_void, ptr};
use std::{
    collections::{BTreeSet, VecDeque},
    ffi::CString,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
    time::Instant,
};

use windows_sys::Win32::System::Threading::{GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_BELOW_NORMAL};

use crate::{
    cache::{GAMEPAD, Key},
    doc::{CachedDoc, DocStorage},
    game::{self, uri, xaml_doc},
    xaml,
};

/// The files that a rebuild for `key` always opens.
///
/// Only name files that exist: the game shows an error message when it is asked for one that does not. That is why the
/// files of UI mods are left out.
fn roots(key: Key) -> Vec<String> {
    let suffix = if key.mode == GAMEPAD { "_c" } else { "" };
    let scale = match key.scaling {
        0 => Some("Minimal"),
        1 => Some("Small"),
        2 => Some("Medium"),
        3 => Some("Large"),
        4 => Some("ExtraLarge"),
        _ => None,
    };
    ["Theme/DefaultTheme", "Theme/DefaultThemeLibs", "StateMachine"]
        .map(|name| format!("{name}{suffix}.xaml"))
        .into_iter()
        .chain(scale.map(|scale| format!("Theme/Scaling/Scaled{scale}{suffix}.xaml")))
        .collect()
}

/// Function pointers the worker needs to construct a `Uri` and run Noesis's text-to-AST parser.
#[derive(Clone, Copy)]
pub(crate) struct WorkerFns {
    /// `Noesis::Uri::Uri(const char*)`
    pub(crate) uri_ctor: game::UriCtor,
    /// `XamlParser::XamlParser(const Uri*, bool)`
    pub(crate) parser_ctor: game::ParserCtor,
    /// `XamlParser::Parse(Stream*)`
    pub(crate) parse_text: game::ParseXamlText,
}

/// One file read on the UI thread, sent to the worker.
struct Job {
    uri: String,
    bytes: Vec<u8>,
    /// Whether to parse it, or only look for the files it includes.
    parse: bool,
}

/// What the worker made of one file. It answers every job, so that no document gets lost.
pub(crate) struct Finished {
    /// URI of the file.
    pub(crate) uri: String,
    /// Parsed document. Its root is null if the game's parser rejected the file.
    pub(crate) doc: Option<CachedDoc>,
    /// Files it includes.
    discovered: Vec<String>,
}

/// In-memory Noesis `Stream` matching the vtable slots called by `0x476bd80` (`+0x30`, `+0x38`, `+0x40`, `+0x48`).
#[repr(C)]
struct MemStream {
    vtable: *const StreamVtable,
    refs: u32,
    pad: u32,
    data: *const u8,
    len: usize,
    pos: usize,
}

unsafe extern "system" fn stream_noop(_: *mut c_void) {}

unsafe extern "system" fn stream_get_pos(stream: *const MemStream) -> u32 {
    // SAFETY: valid `MemStream` passed by Noesis.
    let pos = unsafe { (*stream).pos };
    u32::try_from(pos).unwrap_or(u32::MAX)
}

unsafe extern "system" fn stream_get_len(stream: *const MemStream) -> u32 {
    // SAFETY: valid `MemStream` passed by Noesis.
    let len = unsafe { (*stream).len };
    u32::try_from(len).unwrap_or(u32::MAX)
}

unsafe extern "system" fn stream_read(stream: *mut MemStream, dst: *mut u8, count: u32) -> u32 {
    // SAFETY: valid `MemStream` and writable `dst` of at least `count` bytes provided by Noesis.
    unsafe {
        let s = &mut *stream;
        let remaining = s.len.saturating_sub(s.pos);
        let to_copy = remaining.min(count as usize);
        if to_copy > 0 {
            ptr::copy_nonoverlapping(s.data.add(s.pos), dst, to_copy);
            s.pos = s.pos.saturating_add(to_copy);
        }
        u32::try_from(to_copy).unwrap_or(u32::MAX)
    }
}

type Unused = unsafe extern "system" fn(*mut c_void);

/// The functions of a `Stream`, of which the parser only uses the named ones.
#[repr(C)]
struct StreamVtable {
    before: [Unused; 6],
    position: unsafe extern "system" fn(*const MemStream) -> u32,
    length: unsafe extern "system" fn(*const MemStream) -> u32,
    read: unsafe extern "system" fn(*mut MemStream, *mut u8, u32) -> u32,
    after: [Unused; 7],
}

static STREAM_VTABLE: StreamVtable = StreamVtable {
    before: [stream_noop; 6],
    position: stream_get_pos,
    length: stream_get_len,
    read: stream_read,
    after: [stream_noop; 7],
};

/// UI-thread side of one background batch.
pub(crate) struct Coordinator {
    mode: i32,
    started_at: Instant,
    queue: VecDeque<String>,
    visited: BTreeSet<String>,
    in_flight: usize,
    cached: u32,
    read_us: u128,
    max_read_us: u128,
    cancelled: Arc<AtomicBool>,
    tx: mpsc::Sender<Job>,
    rx: mpsc::Receiver<Finished>,
}

impl Coordinator {
    /// Starts a batch for `key` with its own worker thread.
    pub(crate) fn start(key: Key, fns: WorkerFns) -> Self {
        let (tx, jobs) = mpsc::channel::<Job>();
        let (results, rx) = mpsc::channel::<Finished>();
        let cancelled = Arc::new(AtomicBool::new(false));
        let stop = Arc::clone(&cancelled);
        // Without a thread the first `submit` fails and the batch ends empty.
        let _ = thread::Builder::new()
            .name("bg3-ui-preparse".into())
            .spawn(move || work(&jobs, &results, &stop, fns));
        let roots = roots(key);
        Self {
            mode: key.mode,
            started_at: Instant::now(),
            queue: roots.iter().cloned().collect(),
            visited: roots.into_iter().collect(),
            in_flight: 0,
            cached: 0,
            read_us: 0,
            max_read_us: 0,
            cancelled,
            tx,
            rx,
        }
    }

    /// The next file to read, if any.
    pub(crate) fn next_uri(&mut self) -> Option<String> {
        self.queue.pop_front()
    }

    /// Hands a file to the worker. `read_us` is how long the UI thread took to read it.
    pub(crate) fn submit(&mut self, uri: String, bytes: Vec<u8>, parse: bool, read_us: u128) {
        self.read_us = self.read_us.saturating_add(read_us);
        self.max_read_us = self.max_read_us.max(read_us);
        if self.tx.send(Job { uri, bytes, parse }).is_ok() {
            self.in_flight = self.in_flight.saturating_add(1);
        }
    }

    /// Takes one result, if there is one, and queues the files it includes.
    pub(crate) fn receive(&mut self) -> Option<Finished> {
        let finished = self.rx.try_recv().ok()?;
        self.in_flight = self.in_flight.saturating_sub(1);
        if !self.is_cancelled() {
            for uri in &finished.discovered {
                if self.visited.insert(uri.clone()) {
                    self.queue.push_back(uri.clone());
                }
            }
        }
        Some(finished)
    }

    /// Counts a document that was kept.
    pub(crate) fn note_cached(&mut self) {
        self.cached = self.cached.saturating_add(1);
    }

    /// Asks the worker to stop. Results still come in and must be received until [`Self::is_done`].
    pub(crate) fn cancel(&mut self) {
        self.cancelled.store(true, Ordering::Relaxed);
        self.queue.clear();
    }

    /// Whether [`Self::cancel`] was called.
    pub(crate) fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Relaxed)
    }

    /// Whether nothing is left to read or receive. Dropping the batch then ends its thread.
    pub(crate) fn is_done(&self) -> bool {
        self.queue.is_empty() && self.in_flight == 0
    }

    /// For the log.
    pub(crate) fn summary(&self) -> String {
        format!(
            "{} style docs prepared: {} in {} ms; file reads on the UI thread: {} us in total, {} us at most",
            if self.mode == GAMEPAD { "gamepad" } else { "keyboard" },
            self.cached,
            self.started_at.elapsed().as_millis(),
            self.read_us,
            self.max_read_us,
        )
    }
}

fn work(jobs: &mpsc::Receiver<Job>, results: &mpsc::Sender<Finished>, cancelled: &AtomicBool, fns: WorkerFns) {
    // SAFETY: lowers the priority of our own thread.
    unsafe {
        SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_BELOW_NORMAL);
    }
    while let Ok(Job { uri, bytes, parse }) = jobs.recv() {
        let mut finished = Finished {
            uri,
            doc: None,
            discovered: Vec::new(),
        };
        // Anything unusual is left for the game to parse and report.
        if !cancelled.load(Ordering::Relaxed)
            && let Some(sources) = xaml::extract_dictionary_sources(&bytes)
        {
            finished.discovered = sources
                .iter()
                .filter_map(|source| xaml::resolve_uri(&finished.uri, source))
                .collect();
            if parse {
                finished.doc = parse_in_memory(&finished.uri, &bytes, fns);
            }
        }
        if results.send(finished).is_err() {
            return;
        }
    }
}

/// Storage for a Noesis `Uri`.
#[repr(C, align(8))]
pub(crate) struct RawUri([u8; uri::SIZE]);

impl RawUri {
    /// Builds a `Uri` that needs no destructor: only text that fits inside it is accepted.
    ///
    /// # Safety
    /// `constructor` must be the game's `Uri` constructor.
    pub(crate) unsafe fn new(constructor: game::UriCtor, text: &str) -> Option<Self> {
        if text.len() >= uri::MAX_INLINE_TEXT.saturating_sub(1) {
            return None;
        }
        let text = CString::new(text).ok()?;
        let mut raw = Self([0; uri::SIZE]);
        // SAFETY: `raw` has the size and alignment of a `Uri`; `text` ends with a NUL and fits.
        unsafe { constructor((&raw mut raw).cast(), text.as_ptr()) };
        Some(raw)
    }

    /// Pointer to pass to the game.
    pub(crate) const fn as_ptr(&self) -> *const c_void {
        (&raw const self.0).cast()
    }
}

/// Runs the game's text-to-document parser. It only allocates and interns names, both of which are thread-safe.
fn parse_in_memory(text: &str, bytes: &[u8], fns: WorkerFns) -> Option<CachedDoc> {
    // SAFETY: the constructor of this build.
    let uri = unsafe { RawUri::new(fns.uri_ctor, text) }?;
    let mut stream = MemStream {
        vtable: &raw const STREAM_VTABLE,
        refs: 1,
        pad: 0,
        data: bytes.as_ptr(),
        len: bytes.len(),
        pos: 0,
    };
    let doc = CachedDoc::new(DocStorage::allocate());
    // SAFETY: the storage fits a parser, and `uri` and `stream` outlive the call. The pointer to `uri` is removed after.
    unsafe {
        (fns.parser_ctor)(doc.as_ptr(), uri.as_ptr(), 1);
        (fns.parse_text)(doc.as_ptr(), (&raw mut stream).cast());
        ptr::write(doc.as_ptr().byte_add(xaml_doc::URI_PTR).cast(), ptr::null::<c_void>());
    }
    Some(doc)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roots_follow_the_mode_and_the_scale() {
        let pad = Key {
            mode: GAMEPAD,
            scaling: 4,
            colour_blind: 0,
        };
        assert_eq!(
            roots(pad),
            [
                "Theme/DefaultTheme_c.xaml",
                "Theme/DefaultThemeLibs_c.xaml",
                "StateMachine_c.xaml",
                "Theme/Scaling/ScaledExtraLarge_c.xaml"
            ]
        );
        let unknown_scale = Key {
            mode: 0,
            scaling: 9,
            ..pad
        };
        assert_eq!(
            roots(unknown_scale),
            [
                "Theme/DefaultTheme.xaml",
                "Theme/DefaultThemeLibs.xaml",
                "StateMachine.xaml"
            ]
        );
    }
}
