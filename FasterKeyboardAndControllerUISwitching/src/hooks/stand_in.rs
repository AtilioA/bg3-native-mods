//! Runs the hooks against a small stand-in for the game's UI. It loads, counts and frees like the game does.

use core::sync::atomic::{AtomicI32, AtomicUsize, Ordering::SeqCst};
use std::ffi::CStr;

use super::*;
use crate::game::uri;

/// The hooks keep their state in statics, so one test runs at a time.
static ONE_GAME: Mutex<()> = Mutex::new(());
const BUILD: &Build = &game::BUILDS[0];

/// Counts since the last [`taken`], and parsers that exist.
static LOADED: AtomicUsize = AtomicUsize::new(0);
static MERGED: AtomicUsize = AtomicUsize::new(0);
static PARSED: AtomicUsize = AtomicUsize::new(0);
static BUILT: AtomicUsize = AtomicUsize::new(0);
static SCANNED: AtomicUsize = AtomicUsize::new(0);
static RESTYLED: AtomicUsize = AtomicUsize::new(0);
static UNSUBSCRIBED: AtomicUsize = AtomicUsize::new(0);
static OPENED: AtomicUsize = AtomicUsize::new(0);
static RESET: AtomicUsize = AtomicUsize::new(0);
static PARSERS: AtomicI32 = AtomicI32::new(0);
/// Streams that were opened and not freed.
static STREAMS: AtomicI32 = AtomicI32::new(0);
/// What the file provider returns. No text means that there is no such file.
static FILE: Mutex<Option<&'static str>> = Mutex::new(None);
/// Dictionaries by creation. They are never freed, so their counts stay readable.
static DICTIONARIES: Mutex<Vec<usize>> = Mutex::new(Vec::new());

thread_local! {
    /// Runs inside the next object build.
    static INSIDE: RefCell<Option<Box<dyn FnOnce()>>> = const { RefCell::new(None) };
    /// Dependencies reported to the callback of the test.
    static REPORTED: RefCell<Vec<(Box<[u8]>, i32)>> = const { RefCell::new(Vec::new()) };
}

fn taken(counter: &AtomicUsize) -> usize {
    counter.swap(0, SeqCst)
}

#[repr(C)]
struct Dictionary {
    unused: [usize; 2],
    counted: &'static [Method; 5],
    references: AtomicI32,
}

unsafe extern "system" fn unexpected(_: *mut c_void) -> i32 {
    panic!("the game has another function here")
}

unsafe extern "system" fn add(counted: *mut c_void) -> i32 {
    // SAFETY: the count follows the interface, in `Dictionary`.
    unsafe { (*counted.byte_add(8).cast::<AtomicI32>()).fetch_add(1, SeqCst) }
}

unsafe extern "system" fn release(counted: *mut c_void) -> i32 {
    // SAFETY: as above.
    let before = unsafe { (*counted.byte_add(8).cast::<AtomicI32>()).fetch_sub(1, SeqCst) };
    assert!(before > 0, "released after it was destroyed");
    before
}

static COUNTED: [Method; 5] = [unexpected, unexpected, unexpected, add, release];

/// References to every dictionary, by creation.
fn references() -> Vec<i32> {
    let all = DICTIONARIES.lock().unwrap();
    all.iter()
        // SAFETY: dictionaries are never freed.
        .map(|&at| unsafe { (*(at as *const Dictionary)).references.load(SeqCst) })
        .collect()
}

fn global(rva: game::Rva) -> *mut *mut c_void {
    GAME.get().unwrap().address(rva) as *mut *mut c_void
}

unsafe extern "system" fn set_styles_fn(dictionary: *mut c_void) {
    // SAFETY: the application holds a reference to its styles.
    unsafe {
        let old = global(BUILD.live_styles).replace(dictionary);
        Styles(ptr::NonNull::new(dictionary).unwrap()).add_reference();
        if let Some(old) = ptr::NonNull::new(old) {
            Styles(old).release();
        }
    }
}

unsafe extern "system" fn load_styles_fn(_: *const c_char) {
    LOADED.fetch_add(1, SeqCst);
    let new = Box::leak(Box::new(Dictionary {
        unused: [0; 2],
        counted: &COUNTED,
        references: AtomicI32::new(0),
    }));
    DICTIONARIES.lock().unwrap().push(&raw const *new as usize);
    // SAFETY: a live dictionary.
    unsafe { set_styles_fn((&raw mut *new).cast()) };
    load_xaml("Theme/DefaultTheme.xaml", true);
}

unsafe extern "system" fn load_sub_styles_fn(_: *mut c_void, _: *const c_void) {
    MERGED.fetch_add(1, SeqCst);
}

unsafe extern "system" fn add_sub_styles_fn(_: *mut c_void, _: *mut c_void) -> i32 {
    MERGED.fetch_add(1, SeqCst);
    7
}

unsafe extern "system" fn mod_styles_fn(_: *mut c_void, _: *mut c_void) {
    MERGED.fetch_add(1, SeqCst);
}

unsafe extern "system" fn styles_ready_fn(_: *mut c_void) -> u8 {
    load_xaml("MainUI.xaml", true);
    1
}

unsafe extern "system" fn rebuild_fn(ui: *mut c_void) {
    let nothing = ptr::null_mut::<c_void>();
    // SAFETY: the order of calls in the game. The stand-ins use none of these pointers.
    unsafe {
        load_styles(c"theme".as_ptr());
        restyle_view(nothing, nothing, nothing);
        dependency_scan(nothing, nothing, nothing, None);
        load_sub_styles(nothing, nothing);
        let merged = add_sub_styles(nothing, nothing);
        assert_eq!(merged, if REUSING.get() { 0 } else { 7 });
        mod_styles(ui, nothing);
        assert_eq!(styles_ready(nothing), 1);
        restyle_view(nothing, nothing, nothing);
    }
}

unsafe extern "system" fn restyle_view_fn(_: *mut c_void, _: *mut c_void, _: *const c_void) {
    RESTYLED.fetch_add(1, SeqCst);
}

unsafe extern "system" fn unsubscribe_fn(_: *mut c_void, _: *mut c_void) {
    UNSUBSCRIBED.fetch_add(1, SeqCst);
}

unsafe extern "system" fn uri_ctor_fn(raw: *mut c_void, text: *const c_char) -> *mut c_void {
    // SAFETY: room for a `Uri`, and a C string.
    unsafe {
        let made = make_uri(CStr::from_ptr(text).to_str().unwrap());
        ptr::copy_nonoverlapping((&raw const made).cast::<u8>(), raw.cast(), uri::SIZE);
    }
    raw
}

/// A `Uri` with its text inline.
fn make_uri(text: &str) -> [u64; uri::SIZE / 8] {
    let mut raw = [0; uri::SIZE / 8];
    raw[0] = 1 << (uri::INLINE_FLAG * 8);
    for (index, &byte) in text.as_bytes().iter().enumerate() {
        raw[1 + index / 8] |= u64::from(byte) << (index % 8 * 8);
    }
    raw
}

unsafe extern "system" fn parser_ctor_fn(parser: *mut c_void, uri: *const c_void, _: u8) -> *mut c_void {
    PARSERS.fetch_add(1, SeqCst);
    // SAFETY: room for a parser, which starts with these fields.
    unsafe {
        parser
            .cast::<[*const c_void; 3]>()
            .write([uri, ptr::null(), ptr::null()]);
    };
    parser
}

unsafe extern "system" fn parser_dtor_fn(parser: *mut c_void) {
    assert!(PARSERS.fetch_sub(1, SeqCst) > 0);
    // SAFETY: a parser. A second destruction or a later build would find this.
    unsafe {
        assert_ne!(read::<usize>(parser, xaml_doc::CURSOR), 0xdead, "destroyed twice");
        parser.byte_add(xaml_doc::CURSOR).cast::<usize>().write(0xdead);
    }
}

/// Parses anything but a null stream.
unsafe extern "system" fn parse_xaml_text_fn(parser: *mut c_void, stream: *mut c_void) {
    PARSED.fetch_add(1, SeqCst);
    // SAFETY: a constructed parser.
    unsafe {
        assert!(!read::<*const c_void>(parser, xaml_doc::URI_PTR).is_null());
        parser.byte_add(xaml_doc::ROOT).cast::<*mut c_void>().write(stream);
    }
}

unsafe extern "system" fn build_xaml_objects_fn(
    out: *mut *mut c_void,
    parser: *mut c_void,
    _: *mut c_void,
    uri: *const c_void,
    _: u8,
) -> *mut *mut c_void {
    // SAFETY: a parser with a document, or one whose text was rejected.
    unsafe {
        assert_eq!(read::<*const c_void>(parser, xaml_doc::URI_PTR), uri);
        assert_eq!(read::<usize>(parser, xaml_doc::CURSOR), 0);
        out.write(read(parser, xaml_doc::ROOT));
        // Traversal moves the cursor.
        parser.byte_add(xaml_doc::CURSOR).cast::<usize>().write(1);
        if let Some(inside) = INSIDE.take() {
            inside();
        }
        assert_ne!(
            read::<usize>(parser, xaml_doc::CURSOR),
            0xdead,
            "destroyed while in use"
        );
    }
    BUILT.fetch_add(1, SeqCst);
    out
}

/// Loads a file like the game: a parser on the stack, the text, the objects. Returns whether objects were built.
fn load_xaml(text: &str, good: bool) -> bool {
    let uri = make_uri(text);
    let uri = (&raw const uri).cast::<c_void>();
    let mut parser = [0_u128; xaml_doc::STORAGE_SIZE / 16];
    let parser = (&raw mut parser).cast::<c_void>();
    let mut out = ptr::null_mut();
    let stream = if good { ptr::dangling_mut() } else { ptr::null_mut() };
    // SAFETY: as `LoadXaml` does.
    unsafe {
        parser_ctor_fn(parser, uri, 1);
        parse_xaml_text(parser, stream);
        build_xaml_objects(&raw mut out, parser, ptr::null_mut(), uri, 0);
        parser_dtor_fn(parser);
    }
    !out.is_null()
}

unsafe extern "system" fn restore_state_fn(_: *mut c_void, _: *mut c_void) {
    if let Some(inside) = INSIDE.take() {
        inside();
    }
}

/// Runs `pages` as the game's restore of the pages.
fn restore(pages: impl FnOnce() + 'static) {
    INSIDE.set(Some(Box::new(pages)));
    // SAFETY: the stand-in uses no pointer.
    unsafe { restore_state(ptr::null_mut(), ptr::null_mut()) };
}

unsafe extern "system" fn page_check_fn(out: *mut *const c_void, _: *const c_void) -> *mut *const c_void {
    BUILT.fetch_add(1, SeqCst);
    // SAFETY: the out-pointer of the caller.
    unsafe { out.write(ptr::null()) };
    out
}

/// Reports two dependencies. The text of the second is not inline if the context says so.
unsafe extern "system" fn dependency_scan_fn(
    stream: *mut c_void,
    _: *const c_void,
    context: *mut c_void,
    callback: Option<game::DependencyCallback>,
) {
    SCANNED.fetch_add(1, SeqCst);
    let Some(callback) = callback else { return };
    let first = make_uri("a.png");
    let mut second = make_uri("b.ttf");
    if !stream.is_null() {
        second = make_uri("");
        second[0] = 0;
        second[1] = c"b.ttf".as_ptr() as u64;
    }
    // SAFETY: valid URIs and the context of the callback.
    unsafe {
        callback(context, (&raw const first).cast(), 1);
        callback(context, (&raw const second).cast(), 2);
    }
}

unsafe extern "system" fn report(context: *mut c_void, uri: *const c_void, kind: i32) {
    assert_eq!(context, ptr::dangling_mut(), "the game gets its own context back");
    // SAFETY: a valid URI.
    let text = unsafe { uri_key(uri) }.unwrap();
    REPORTED.with_borrow_mut(|all| all.push((text, kind)));
}

unsafe extern "system" fn nothing2(_: *mut c_void, _: *const c_void) {}

unsafe extern "system" fn tooltips_init_fn(manager: *mut c_void) {
    // SAFETY: a tooltip manager. The game would now follow the subscription that is left.
    assert!(unsafe { read::<*const c_void>(manager, tooltips::SUBSCRIPTION) }.is_null());
}

unsafe extern "system" fn tooltips_reset_fn(_: *mut c_void) {
    RESET.fetch_add(1, SeqCst);
}

#[repr(C)]
struct Stream {
    functions: &'static [usize; 10],
    references: u32,
    text: &'static str,
}

unsafe extern "system" fn open(_: *mut c_void, out: *mut *mut c_void, _: *const c_void) -> *mut c_void {
    static FUNCTIONS: OnceLock<[usize; 10]> = OnceLock::new();
    OPENED.fetch_add(1, SeqCst);
    let functions = FUNCTIONS.get_or_init(|| {
        let mut all = [unexpected as *const () as usize; 10];
        all[4] = destroy_stream as *const () as usize;
        all[7] = stream_length as *const () as usize;
        all[8] = stream_read as *const () as usize;
        all[9] = stream_close as *const () as usize;
        all
    });
    if let Some(text) = *FILE.lock().unwrap() {
        STREAMS.fetch_add(1, SeqCst);
        let stream = Box::new(Stream {
            functions,
            references: 1,
            text,
        });
        // SAFETY: the out-pointer of the caller.
        unsafe { out.write(Box::into_raw(stream).cast()) };
    }
    out.cast()
}

unsafe extern "system" fn stream_length(stream: *const Stream) -> u32 {
    // SAFETY: an open stream. The file "short" ends before its length.
    let text = unsafe { (*stream).text };
    u32::try_from(text.len()).unwrap() + u32::from(text == "short")
}

unsafe extern "system" fn stream_read(stream: *const Stream, to: *mut u8, room: u32) -> u32 {
    // SAFETY: an open stream and a buffer of `room` bytes.
    unsafe {
        let text = (*stream).text.as_bytes();
        let count = text.len().min(room as usize);
        ptr::copy_nonoverlapping(text.as_ptr(), to, count);
        u32::try_from(count).unwrap()
    }
}

unsafe extern "system" fn stream_close(_: *mut c_void) {}

unsafe extern "system" fn destroy_stream(stream: *mut Stream) {
    STREAMS.fetch_sub(1, SeqCst);
    // SAFETY: the last reference is gone.
    drop(unsafe { Box::from_raw(stream) });
}

/// The game's UI and settings.
struct Ui {
    object: Vec<u64>,
    settings: &'static mut [u64],
    _one: std::sync::MutexGuard<'static, ()>,
}

/// Starts with empty caches and no styles.
fn start() -> Ui {
    let one = ONE_GAME.lock().unwrap_or_else(PoisonError::into_inner);
    let game = GAME.get_or_init(|| {
        macro_rules! stand_ins {
            ($($field:expr => $function:expr, $type:ty;)*) => {
                &[$(($field as usize, $function as $type as usize)),*]
            };
        }
        let functions: &[(usize, usize)] = stand_ins![
            BUILD.rebuild[0].target => rebuild_fn, game::Rebuild;
            BUILD.load_styles.target => load_styles_fn, game::LoadStyles;
            BUILD.load_sub_styles[0].target => load_sub_styles_fn, game::LoadSubStyles;
            BUILD.add_sub_styles[0].target => add_sub_styles_fn, game::AddSubStyles;
            BUILD.mod_styles.target => mod_styles_fn, game::ModStyles;
            BUILD.styles_ready.target => styles_ready_fn, game::StylesReady;
            BUILD.page_check.target => page_check_fn, game::PageCheck;
            BUILD.dependency_scan.target => dependency_scan_fn, game::DependencyScan;
            BUILD.restyle_view.target => restyle_view_fn, game::RestyleView;
            BUILD.unsubscribe_styles.target => unsubscribe_fn, game::UnsubscribeStyles;
            BUILD.restore_state.target => restore_state_fn, game::RestoreState;
            BUILD.parse_xaml_text.target => parse_xaml_text_fn, game::ParseXamlText;
            BUILD.build_xaml_objects.target => build_xaml_objects_fn, game::BuildXamlObjects;
            BUILD.parser_ctor.target => parser_ctor_fn, game::ParserCtor;
            BUILD.parser_dtor.target => parser_dtor_fn, game::ParserDtor;
            BUILD.canvas_update.target => nothing2, game::CanvasUpdate;
            BUILD.uri_ctor.target => uri_ctor_fn, game::UriCtor;
            BUILD.tooltips_init.target => tooltips_init_fn, game::Tooltips;
            BUILD.tooltips_reset.target => tooltips_reset_fn, game::Tooltips;
            BUILD.set_styles => set_styles_fn, game::SetStyles;
        ];
        let base = crate::fake_game::map(BUILD.image_size as usize, functions);
        Game { build: BUILD, base }
    });
    let mut functions = [unexpected as *const () as usize; 6];
    functions[5] = open as *const () as usize;
    let provider = Box::leak(Box::new(Box::leak(Box::new(functions)).as_ptr()));
    let settings = Box::leak(vec![0_u64; 0x100].into_boxed_slice());
    clear_docs(*game);
    update_cache(|cache| cache.drop_except(None));
    SCANS.lock().unwrap().clear();
    INTACT_PAGES.lock().unwrap().clear();
    DICTIONARIES.lock().unwrap().clear();
    // SAFETY: globals in the stand-in image.
    unsafe {
        global(BUILD.live_styles).write(ptr::null_mut());
        global(BUILD.xaml_provider).write((&raw mut *provider).cast());
        global(BUILD.settings).write(settings.as_mut_ptr().cast());
    }
    for counter in [
        &LOADED,
        &MERGED,
        &PARSED,
        &BUILT,
        &SCANNED,
        &RESTYLED,
        &UNSUBSCRIBED,
        &OPENED,
        &RESET,
    ] {
        taken(counter);
    }
    assert_eq!((PARSERS.load(SeqCst), STREAMS.load(SeqCst)), (0, 0));
    Ui {
        object: vec![0; 0x600],
        settings,
        _one: one,
    }
}

impl Ui {
    /// Rebuilds the UI for `mode`. Returns how often the game loaded its styles.
    fn rebuild(&mut self, mode: i32, flags: u8) -> usize {
        // SAFETY: fields inside the stand-in objects.
        unsafe {
            let ui = self.object.as_mut_ptr().cast::<c_void>();
            ui.byte_add(game_ui::MODE).cast::<i32>().write(mode);
            ui.byte_add(game_ui::RELOAD_FLAGS).cast::<u8>().write(flags);
            rebuild(ui);
        }
        assert!(!SKIP_SCAN.get() && !SKIP_RESTYLE.get() && !REUSING.get() && REBUILD.get().is_none());
        // The old view leaves the new styles, and only the new view is restyled.
        assert_eq!((taken(&UNSUBSCRIBED), taken(&RESTYLED), taken(&SCANNED)), (1, 1, 0));
        let loaded = taken(&LOADED);
        assert_eq!(taken(&MERGED), loaded * 3, "kept styles must not grow");
        loaded
    }
}

const SWITCH: u8 = game_ui::RELOAD_MODE_SWITCH;
const EVERYTHING: u8 = game_ui::RELOAD_EVERYTHING;

#[test]
fn switches_reuse_styles_and_release_the_ones_that_are_out_of_date() {
    let mut ui = start();
    // One reference is the application's, the other is ours.
    assert_eq!((ui.rebuild(0, EVERYTHING), references()), (1, vec![2]));
    assert_eq!((ui.rebuild(1, SWITCH), references()), (1, vec![1, 2]));
    assert_eq!((ui.rebuild(0, SWITCH), references()), (0, vec![2, 1]));
    assert_eq!((ui.rebuild(1, SWITCH), references()), (0, vec![1, 2]));

    // SAFETY: a byte inside the stand-in settings.
    unsafe {
        ui.settings
            .as_mut_ptr()
            .cast::<u8>()
            .add(settings::COLOUR_BLIND)
            .write(2);
    }
    assert_eq!((ui.rebuild(0, SWITCH), references()), (1, vec![0, 0, 2]));
    assert_eq!((ui.rebuild(1, SWITCH), references()), (1, vec![0, 0, 1, 2]));

    // The list of UI mods changes: only the styles in use get the new ones.
    // SAFETY: the stand-in uses no pointer.
    unsafe { mod_styles_live(ptr::null_mut(), ptr::null_mut()) };
    assert_eq!((taken(&MERGED), references()), (1, vec![0, 0, 0, 2]));
    assert_eq!((ui.rebuild(0, SWITCH), references()), (1, vec![0, 0, 0, 1, 2]));

    let both = SWITCH | EVERYTHING;
    assert_eq!((ui.rebuild(0, both), references()), (1, vec![0, 0, 0, 0, 0, 2]));

    // SAFETY: a global in the stand-in image.
    unsafe { global(BUILD.settings).write(ptr::null_mut()) };
    assert_eq!(ui.rebuild(1, SWITCH), 1, "without settings, nothing is kept");
    assert_eq!(references(), [0, 0, 0, 0, 0, 0, 1]);
}

#[test]
fn documents_are_parsed_once_and_destroyed_once() {
    let mut ui = start();
    let page = || load_xaml("Pages/HotBar.xaml", true);
    assert!(page() && page());
    assert_eq!(
        (taken(&PARSED), taken(&BUILT)),
        (2, 2),
        "outside a rebuild, nothing is kept"
    );
    assert_eq!(PARSERS.load(SeqCst), 0);

    restore(move || assert!(page() && page()));
    restore(move || assert!(page()));
    assert_eq!((taken(&PARSED), taken(&BUILT), PARSERS.load(SeqCst)), (1, 3, 1));

    // A page that contains itself needs a second document.
    restore(move || {
        INSIDE.set(Some(Box::new(move || assert!(page()))));
        assert!(page());
    });
    assert_eq!((taken(&PARSED), taken(&BUILT), PARSERS.load(SeqCst)), (1, 2, 1));

    // Rejected text: the game sees the failure every time.
    restore(|| assert!(!load_xaml("Pages/Bad.xaml", false) && !load_xaml("Pages/Bad.xaml", false)));
    assert_eq!((taken(&PARSED), PARSERS.load(SeqCst)), (2, 1));
    restore(|| assert!(load_xaml("", true)));
    assert_eq!((taken(&PARSED), PARSERS.load(SeqCst)), (1, 1), "a file without a name");

    // The mods change while a page is being built, and the page is loaded again inside.
    restore(move || {
        INSIDE.set(Some(Box::new(move || {
            // SAFETY: the stand-in uses no pointer.
            unsafe { mod_styles_live(ptr::null_mut(), ptr::null_mut()) };
            assert!(page());
        })));
        assert!(page());
    });
    assert_eq!(
        (taken(&PARSED), PARSERS.load(SeqCst)),
        (1, 1),
        "only the newer one is left"
    );
    assert_eq!(taken(&MERGED), 1);

    // Documents of styles are of no use once both sets of styles are kept.
    ui.rebuild(0, SWITCH);
    assert_eq!((taken(&PARSED), PARSERS.load(SeqCst)), (2, 3));
    ui.rebuild(1, SWITCH);
    assert_eq!((taken(&PARSED), PARSERS.load(SeqCst)), (0, 3));
    restore(|| {});
    assert_eq!(PARSERS.load(SeqCst), 2);
    ui.rebuild(1, EVERYTHING);
    assert_eq!((taken(&PARSED), PARSERS.load(SeqCst)), (2, 2), "read again");
    ACTIVE_DOCS.with_borrow(|active| assert_eq!(active.len(), 0));
}

#[test]
fn repeated_scans_report_the_same_dependencies() {
    let _ui = start();
    let scan = |name: &str, stream: *mut c_void, callback: Option<game::DependencyCallback>| {
        let uri = make_uri(name);
        // SAFETY: a valid URI. The stand-in uses the stream as a flag.
        unsafe { dependency_scan(stream, (&raw const uri).cast(), ptr::dangling_mut(), callback) };
        (REPORTED.take(), taken(&SCANNED))
    };
    let all: Vec<(Box<[u8]>, i32)> = vec![(b"a.png".as_slice().into(), 1), (b"b.ttf".as_slice().into(), 2)];
    assert_eq!(scan("page", ptr::null_mut(), Some(report)), (all.clone(), 1));
    assert_eq!(scan("page", ptr::null_mut(), Some(report)), (all.clone(), 0));
    // A text that is not inline may be gone later, so this page is scanned every time.
    for _ in 0..2 {
        assert_eq!(scan("long", ptr::dangling_mut(), Some(report)), (all.clone(), 1));
    }
    assert_eq!(scan("page", ptr::null_mut(), None), (vec![], 1));
}

#[test]
fn only_intact_pages_skip_the_check_of_the_game() {
    let _ui = start();
    let check = |name: &str, file: Option<&'static str>| {
        *FILE.lock().unwrap() = file;
        let uri = make_uri(name);
        let mut out = ptr::dangling();
        // SAFETY: an out-pointer and a valid URI.
        unsafe { page_check(&raw mut out, (&raw const uri).cast()) };
        assert!(!SKIP_SCAN.get());
        assert_eq!(STREAMS.load(SeqCst), 0);
        assert_eq!(out.is_null(), taken(&BUILT) == 1);
        (!out.is_null(), taken(&OPENED))
    };
    assert_eq!(check("good", Some("<Page/>")), (true, 1));
    assert_eq!(check("good", None), (true, 0), "read once");
    assert_eq!(check("bad", Some("<Page>")), (false, 1));
    assert_eq!(check("bad", Some("short")), (false, 1));
    assert_eq!(check("bad", None), (false, 1), "no such file");
    assert_eq!(check("bad", Some("<Page/>")), (true, 1), "a failure is not remembered");
    // SAFETY: a global in the stand-in image.
    unsafe { global(BUILD.xaml_provider).write(ptr::null_mut()) };
    assert_eq!(check("other", Some("<Page/>")), (false, 0));
}

/// Runs frames until the preparation has ended.
fn frames() {
    PREPARE_SINCE.set(Instant::now().checked_sub(PREPARE_AFTER));
    let start = Instant::now();
    loop {
        // SAFETY: the stand-in uses no pointer.
        unsafe { canvas_update(ptr::null_mut(), ptr::null()) };
        if PREPARING.with_borrow(Option::is_none) {
            return;
        }
        assert!(
            start.elapsed() < Duration::from_secs(20),
            "the preparation does not end"
        );
        std::thread::sleep(Duration::from_millis(1));
    }
}

#[test]
fn styles_of_the_other_interface_are_prepared_while_idle() {
    let mut ui = start();
    *FILE.lock().unwrap() = Some("<ResourceDictionary/>");
    frames();
    assert_eq!(taken(&OPENED), 0, "nothing to prepare before the first styles");
    ui.rebuild(1, EVERYTHING);
    let before = PARSERS.load(SeqCst);
    taken(&PARSED);
    frames();
    // Two themes, the state machine and the scaling, for the keyboard. The gamepad stand-in loaded the first theme.
    assert_eq!((taken(&OPENED), STREAMS.load(SeqCst)), (4, 0));
    assert_eq!(taken(&PARSED), 3);
    assert_eq!(PARSERS.load(SeqCst), before + 3);
    ui.rebuild(0, SWITCH);
    assert_eq!(taken(&PARSED), 0);
    frames();
    assert_eq!(taken(&OPENED), 0, "both are kept");

    // A reload during the preparation drops everything that it made.
    ui.rebuild(0, EVERYTHING);
    PREPARE_SINCE.set(Instant::now().checked_sub(PREPARE_AFTER));
    for _ in 0..3 {
        // SAFETY: the stand-in uses no pointer.
        unsafe { canvas_update(ptr::null_mut(), ptr::null()) };
    }
    ui.rebuild(0, EVERYTHING);
    frames();
    frames();
    clear_docs(*GAME.get().unwrap());
    assert_eq!((PARSERS.load(SeqCst), STREAMS.load(SeqCst)), (0, 0));
}

#[test]
fn a_lost_tooltip_subscription_is_dropped_before_the_game_follows_it() {
    let _ui = start();
    let canvas = [0_usize; 14];
    let mut owner = [0_usize; 11];
    owner[tooltips::CANVAS / 8] = &raw const canvas as usize;
    // Subscribed to a list that cannot be read.
    let subscription = [GAME.get().unwrap().address(BUILD.unsubscribe), 0, 0, 1, 5];
    let mut manager = [0_usize; 14];
    manager[tooltips::CANVAS_OWNER / 8] = &raw const owner as usize;
    for (held, resets) in [(0, 0), (&raw const subscription as usize, 1)] {
        manager[tooltips::SUBSCRIPTION / 8] = held;
        // SAFETY: laid out like the game's object.
        unsafe { tooltips_init(manager.as_mut_ptr().cast()) };
        assert_eq!(taken(&RESET), resets);
    }
}
