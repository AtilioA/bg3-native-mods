//! Parses the styles of the other interface in the background, so that the first switch has less to do.
//!
//! The UI thread reads the files, at most one per frame, because the game's file provider may not be thread-safe. A
//! low-priority thread finds the files they include and parses the text. Building objects stays with the switch itself.

use core::{ffi::c_void, ptr};
use std::{
    ffi::CString,
    sync::mpsc::{Receiver, RecvTimeoutError},
    thread,
    time::{Duration, Instant},
};

use mod_core::{
    batch::{Batch, Job, Worker},
    cache::{GAMEPAD, Key},
};
use windows_sys::Win32::System::Threading::{GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_BELOW_NORMAL};

use crate::{
    doc::{CachedDoc, DocStorage},
    game::{self, uri, xaml_doc},
    hot, xaml,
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

// untested: does nothing, for functions that the parser does not call.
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
    /// The files. A document has a null root if the game's parser rejected the file.
    pub(crate) files: Batch<CachedDoc>,
    mode: i32,
    started_at: Instant,
    cached: u32,
    read_us: u128,
    max_read_us: u128,
}

impl Coordinator {
    /// Starts a batch for `key` with its own worker thread.
    pub(crate) fn start(key: Key, fns: WorkerFns) -> Self {
        let (files, worker) = Batch::new(roots(key));
        // Without a thread the first `submit` fails and the batch ends empty.
        let _ = thread::Builder::new()
            .name("bg3-ui-preparse".into())
            .spawn(move || work(worker, fns));
        Self {
            files,
            mode: key.mode,
            started_at: Instant::now(),
            cached: 0,
            read_us: 0,
            max_read_us: 0,
        }
    }

    /// Hands a file to the worker. `read_us` is how long the UI thread took to read it.
    pub(crate) fn submit(&mut self, job: Job, read_us: u128) {
        self.read_us = self.read_us.saturating_add(read_us);
        self.max_read_us = self.max_read_us.max(read_us);
        self.files.submit(job);
    }

    /// Counts a document that was kept.
    pub(crate) fn note_cached(&mut self) {
        self.cached = self.cached.saturating_add(1);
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

/// Waits for a job. `None` ends the worker: the batch is over, or a reload left it without a UI thread.
fn next_job(jobs: &Receiver<Job>) -> Option<Job> {
    loop {
        match jobs.recv_timeout(Duration::from_secs(1)) {
            Ok(job) => return Some(job),
            Err(RecvTimeoutError::Timeout) if !hot::retired() => {}
            Err(_) => return None,
        }
    }
}

fn work(worker: Worker<CachedDoc>, fns: WorkerFns) {
    // SAFETY: lowers the priority of our own thread.
    unsafe {
        SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_BELOW_NORMAL);
    }
    worker.run(next_job, |job| {
        // Anything unusual is left for the game to parse and report.
        let Some(sources) = xaml::extract_dictionary_sources(&job.bytes) else {
            return (None, Vec::new());
        };
        let discovered = sources
            .iter()
            .filter_map(|source| xaml::resolve_uri(&job.uri, source))
            .collect();
        let doc = if job.parse {
            parse_in_memory(&job.uri, &job.bytes, fns)
        } else {
            None
        };
        (doc, discovered)
    });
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

    /// Reads the stream through its function table, as the game's parser does, in pieces that do not fit evenly.
    #[test]
    fn parser_reads_the_whole_file_and_nothing_after_it() {
        const FILE: &[u8] = b"<Page Title=\"seventeen\"/>";
        const PIECE: usize = 7;

        unsafe extern "system" fn uri_ctor(raw: *mut c_void, text: *const core::ffi::c_char) -> *mut c_void {
            // SAFETY: `RawUri::new` passes a buffer for a whole `Uri` and a text that fits.
            unsafe {
                let length = core::ffi::CStr::from_ptr(text).to_bytes_with_nul().len();
                raw.byte_add(uri::INLINE_FLAG).cast::<u8>().write(1);
                ptr::copy_nonoverlapping(text.cast::<u8>(), raw.byte_add(uri::TEXT).cast(), length);
            }
            raw
        }
        unsafe extern "system" fn parser_ctor(parser: *mut c_void, uri: *const c_void, _: u8) -> *mut c_void {
            // SAFETY: storage for a parser, as in the game.
            unsafe { parser.byte_add(xaml_doc::URI_PTR).cast::<*const c_void>().write(uri) };
            parser
        }
        unsafe extern "system" fn parse_text(parser: *mut c_void, stream: *mut c_void) {
            // SAFETY: a constructed parser and a live `MemStream`.
            unsafe {
                let uri = parser.byte_add(xaml_doc::URI_PTR).cast::<*const c_void>().read();
                assert_eq!(crate::scan::uri_key(uri).as_deref(), Some(&b"Theme/a.xaml"[..]));
                let table = &**stream.cast::<*const StreamVtable>();
                assert_eq!((table.length)(stream.cast()) as usize, FILE.len());
                let mut read = Vec::new();
                loop {
                    let mut piece = [0_u8; PIECE];
                    let count = (table.read)(stream.cast(), piece.as_mut_ptr(), 7) as usize;
                    read.extend_from_slice(&piece[..count]);
                    assert_eq!((table.position)(stream.cast()) as usize, read.len());
                    if count == 0 {
                        break;
                    }
                }
                assert_eq!(read, FILE);
            }
        }
        let fns = WorkerFns {
            uri_ctor,
            parser_ctor,
            parse_text,
        };
        let doc = parse_in_memory("Theme/a.xaml", FILE, fns).unwrap();
        // SAFETY: the storage came from `parse_in_memory` and has no other owner.
        unsafe {
            let uri = doc.as_ptr().byte_add(xaml_doc::URI_PTR).cast::<*const c_void>();
            assert!(
                uri.read().is_null(),
                "the document must not keep the address of a local"
            );
            DocStorage::deallocate(doc.storage());
        }
    }
}
