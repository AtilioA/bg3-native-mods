//! What the redirected calls do.
//!
//! On every switch the game throws its style dictionaries away and reads them again. Here the ones it built are kept, so
//! switching back reuses them. The first switch reads less: UI files are not parsed an extra time just to announce their
//! images, and pages of UI mods are not built just to see whether they load.
//!
//! It also closes a race in the vanilla game that quick switching can hit, see [`tooltips_init`].

use core::{
    cell::{Cell, RefCell},
    ffi::{c_char, c_void},
    ptr,
};
use std::{
    collections::BTreeSet,
    sync::{
        Mutex, OnceLock, PoisonError,
        atomic::{AtomicBool, AtomicU32, Ordering},
    },
    time::{Duration, Instant},
};

use mod_core::{
    batch::Job,
    cache::{GAMEPAD, Key, StyleCache},
    docs::{Checkout, DocCache, DocKind},
};

use crate::{
    config::Config,
    doc::{CachedDoc, DocStorage},
    game::{self, Build, game_ui, settings, tooltips, xaml_doc},
    log,
    patch::{self, Redirect},
    preparse::{Coordinator, RawUri, WorkerFns},
    scan::{InlineUri, RecordedDependency, ScanCache, uri_key},
    xaml,
};

/// A style dictionary that we hold a reference to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Styles(ptr::NonNull<c_void>);

// SAFETY: only an address here; the game rebuilds and releases dictionaries on one thread, inside our hooks.
unsafe impl Send for Styles {}

#[derive(Clone, Copy)]
struct Game {
    build: &'static Build,
    base: usize,
}

static GAME: OnceLock<Game> = OnceLock::new();
static CACHE: Mutex<StyleCache<Styles>> = Mutex::new(StyleCache::new());
static SCANS: Mutex<ScanCache> = Mutex::new(ScanCache::new());
static DOCS: Mutex<DocCache<CachedDoc>> = Mutex::new(DocCache::new());
/// Pages found intact since the UI files were last read again. Mods name the same pages many times.
static INTACT_PAGES: Mutex<BTreeSet<Box<[u8]>>> = Mutex::new(BTreeSet::new());
static PAGES_QUICK: AtomicU32 = AtomicU32::new(0);
static PAGES_FULL: AtomicU32 = AtomicU32::new(0);
static SCANS_REPLAYED: AtomicU32 = AtomicU32::new(0);
static RESTYLES_SKIPPED: AtomicU32 = AtomicU32::new(0);
static DOCS_REUSED: AtomicU32 = AtomicU32::new(0);
static DOCS_PARSED: AtomicU32 = AtomicU32::new(0);
static STYLE_DOCS_REUSED: AtomicU32 = AtomicU32::new(0);
static STYLE_DOCS_PARSED: AtomicU32 = AtomicU32::new(0);
static HAS_STYLE_DOCS: AtomicBool = AtomicBool::new(false);
static CONFIG: OnceLock<Config> = OnceLock::new();

/// How long the UI must be unchanged before the styles of the other interface are prepared.
const PREPARE_AFTER: Duration = Duration::from_secs(2);

/// Pending cached document handoff from `parse_xaml_text` to `build_xaml_objects` for one `LoadXaml` frame.
struct ActiveDoc {
    stack_parser: *mut c_void,
    doc: CachedDoc,
    key: Box<[u8]>,
}

thread_local! {
    /// What the current rebuild loads styles for.
    static REBUILD: Cell<Option<Key>> = const { Cell::new(None) };
    /// The current rebuild uses kept styles.
    static REUSING: Cell<bool> = const { Cell::new(false) };
    /// Files opened now do not need the extra parse.
    static SKIP_SCAN: Cell<bool> = const { Cell::new(false) };
    /// The current rebuild has not created the new view yet, so the old view does not need restyling.
    static SKIP_RESTYLE: Cell<bool> = const { Cell::new(false) };
    /// Currently inside `restoreState`, where page and nested dictionary documents may be cached.
    static RESTORING: Cell<bool> = const { Cell::new(false) };
    /// Stack of active `LoadXaml` calls currently holding a checked-out cached document.
    static ACTIVE_DOCS: RefCell<Vec<ActiveDoc>> = const { RefCell::new(Vec::new()) };
    /// The styles of the other interface may be worth preparing since this moment.
    static PREPARE_SINCE: Cell<Option<Instant>> = const { Cell::new(None) };
    /// The background batch, until all of its results are in.
    static PREPARING: RefCell<Option<Coordinator>> = const { RefCell::new(None) };
}

/// Sets the options. Call before [`install`].
pub(crate) fn set_config(config: Config) {
    let _ = CONFIG.set(config);
}

/// Redirects the game's calls to this module.
///
/// # Safety
/// `base` must be the loaded executable that `build` describes, before its UI starts.
pub(crate) unsafe fn install(build: &'static Build, base: usize) -> Result<(), String> {
    let game = Game { build, base };
    // SAFETY: inside the mapped executable, whose size was checked.
    let bytes = unsafe { ptr::read_unaligned(game.address(build.set_styles) as *const [u8; 11]) };
    if bytes != build.set_styles_bytes {
        return Err(format!("unexpected code at {:#x}", build.set_styles));
    }
    for site in [
        build.tooltips_reset,
        build.unsubscribe_styles,
        build.parser_ctor,
        build.parser_dtor,
        build.uri_ctor,
    ] {
        let at = game.address(site.at);
        // SAFETY: inside the mapped executable, whose size was checked.
        let code = unsafe { ptr::read_unaligned(at as *const [u8; 5]) };
        if patch::call_target(at, code) != Some(game.address(site.target)) {
            return Err(format!("unexpected code at {:#x}", site.at));
        }
    }
    let groups: [(&[game::CallSite], usize); 15] = [
        (&build.rebuild, rebuild as game::Rebuild as usize),
        (&[build.load_styles], load_styles as game::LoadStyles as usize),
        (&build.load_sub_styles, load_sub_styles as game::LoadSubStyles as usize),
        (&build.add_sub_styles, add_sub_styles as game::AddSubStyles as usize),
        (&[build.mod_styles], mod_styles as game::ModStyles as usize),
        (&[build.mod_styles_live], mod_styles_live as game::ModStyles as usize),
        (&[build.styles_ready], styles_ready as game::StylesReady as usize),
        (&[build.page_check], page_check as game::PageCheck as usize),
        (
            &[build.dependency_scan],
            dependency_scan as game::DependencyScan as usize,
        ),
        (&[build.restyle_view], restyle_view as game::RestyleView as usize),
        (&[build.restore_state], restore_state as game::RestoreState as usize),
        (
            &[build.parse_xaml_text],
            parse_xaml_text as game::ParseXamlText as usize,
        ),
        (
            &[build.build_xaml_objects],
            build_xaml_objects as game::BuildXamlObjects as usize,
        ),
        (&[build.canvas_update], canvas_update as game::CanvasUpdate as usize),
        (&[build.tooltips_init], tooltips_init as game::Tooltips as usize),
    ];
    let calls: Vec<Redirect> = groups
        .into_iter()
        .flat_map(move |(sites, replacement)| {
            sites.iter().map(move |site| Redirect {
                at: game.address(site.at),
                expected: game.address(site.target),
                replacement,
            })
        })
        .collect();
    // The hooks need this as soon as the first call is redirected.
    if GAME.set(game).is_err() {
        return Err("installed twice".into());
    }
    // SAFETY: addresses belong to this build (caller) and each replacement matches the type listed for its call sites.
    unsafe { patch::redirect(&calls, &build.sequences().map(|sites| patch::span(base, &sites))) }
        .map_err(|error| error.to_string())
}

impl Game {
    fn address(&self, rva: game::Rva) -> usize {
        self.base.wrapping_add(rva as usize)
    }

    /// Reads a global pointer.
    fn global(&self, rva: game::Rva) -> *mut c_void {
        // SAFETY: a pointer-sized global of this build.
        unsafe { ptr::read(self.address(rva) as *const *mut c_void) }
    }

    fn live_styles(&self) -> Option<Styles> {
        ptr::NonNull::new(self.global(self.build.live_styles)).map(Styles)
    }

    /// The settings that decide which styles `ui` needs now.
    ///
    /// # Safety
    /// `ui` must be the game's `GameUI`.
    unsafe fn key(&self, ui: *mut c_void) -> Option<Key> {
        let options = self.global(self.build.settings);
        if options.is_null() {
            return None;
        }
        // SAFETY: fields of live game objects.
        unsafe {
            Some(Key {
                mode: read(ui, game_ui::MODE),
                scaling: read(options, settings::SCALING),
                colour_blind: read(options, settings::COLOUR_BLIND),
            })
        }
    }
}

/// # Safety
/// `object` must have a `T` at `offset`.
unsafe fn read<T: Copy>(object: *mut c_void, offset: usize) -> T {
    // SAFETY: caller.
    unsafe { ptr::read(object.byte_add(offset).cast()) }
}

/// Virtual function at byte `offset` of the vtable of `object`.
///
/// # Safety
/// `object` must be a C++ object with that virtual function, and `F` a function pointer of its type.
unsafe fn virtual_function<F: Copy>(object: *mut c_void, offset: usize) -> F {
    const { assert!(size_of::<F>() == size_of::<usize>()) };
    // SAFETY: caller.
    unsafe {
        let vtable = ptr::read(object.cast::<*mut c_void>());
        read(vtable, offset)
    }
}

type Method = unsafe extern "system" fn(*mut c_void) -> i32;

impl Styles {
    /// Offset of the reference-counting interface in a dictionary.
    const COUNTED: usize = 0x10;

    fn call(self, offset: usize) {
        // SAFETY: a live dictionary; +0x18 adds and +0x20 releases a reference through this interface.
        unsafe {
            let counted = self.0.as_ptr().byte_add(Self::COUNTED);
            virtual_function::<Method>(counted, offset)(counted);
        }
    }

    fn add_reference(self) {
        self.call(0x18);
    }

    fn release(self) {
        self.call(0x20);
    }
}

/// Changes the cache, then releases what fell out. The game may run code on release, so the lock is gone by then.
fn update_cache(change: impl FnOnce(&mut StyleCache<Styles>) -> Vec<Styles>) {
    let dropped = change(&mut CACHE.lock().unwrap_or_else(PoisonError::into_inner));
    for styles in dropped {
        styles.release();
    }
}

/// Destroys a cached `XamlParser` and frees its heap storage outside any lock.
fn destroy_doc(game: Game, doc: CachedDoc) {
    // SAFETY: `doc` was constructed by `parser_ctor`, is no longer referenced, and runs on the UI thread.
    unsafe {
        let dtor = function!(game.address(game.build.parser_dtor.target) => game::ParserDtor);
        dtor(doc.as_ptr());
        DocStorage::deallocate(doc.storage());
    }
}

fn clear_docs(game: Game) {
    HAS_STYLE_DOCS.store(false, Ordering::Relaxed);
    let dropped = DOCS.lock().unwrap_or_else(PoisonError::into_inner).clear();
    for doc in dropped {
        destroy_doc(game, doc);
    }
}

fn clear_style_docs(game: Game) {
    HAS_STYLE_DOCS.store(false, Ordering::Relaxed);
    let dropped = DOCS.lock().unwrap_or_else(PoisonError::into_inner).clear_styles();
    for doc in dropped {
        destroy_doc(game, doc);
    }
}

fn interface(mode: i32) -> &'static str {
    if mode == GAMEPAD { "gamepad" } else { "keyboard" }
}

unsafe extern "system" fn rebuild(ui: *mut c_void) {
    let Some(game) = GAME.get() else {
        return;
    };
    // SAFETY: the function this call site was verified to call.
    let original = unsafe { function!(game.address(game.build.rebuild[0].target) => game::Rebuild) };
    let start = Instant::now();
    // SAFETY: the game passes its live GameUI.
    let (key, flags) = unsafe { (game.key(ui), read::<u8>(ui, game_ui::RELOAD_FLAGS)) };
    // Only a switch may reuse styles. Any other rebuild is there to read them again.
    let switching = flags & game_ui::RELOAD_MODE_SWITCH != 0 && flags & game_ui::RELOAD_EVERYTHING == 0;
    stop_preparing(*game, switching);
    if !switching {
        SCANS.lock().unwrap_or_else(PoisonError::into_inner).clear();
        INTACT_PAGES.lock().unwrap_or_else(PoisonError::into_inner).clear();
        clear_docs(*game);
    }
    update_cache(|cache| match key {
        Some(key) if switching => cache.drop_other_settings(key),
        _ => cache.drop_except(None),
    });
    REBUILD.set(key);
    REUSING.set(false);
    SKIP_SCAN.set(true);
    SKIP_RESTYLE.set(true);
    // SAFETY: same call the game made.
    unsafe { original(ui) };
    SKIP_RESTYLE.set(false);
    SKIP_SCAN.set(false);
    REBUILD.set(None);
    PREPARE_SINCE.set(Some(Instant::now()));
    let Some(key) = key else { return };
    let styles = if REUSING.replace(false) { "reused" } else { "loaded" };
    log::line(format_args!(
        "{} styles {styles}, UI rebuilt in {} ms; style docs: {} reused, {} parsed; restyles skipped: {}; mod pages checked: {} quick, {} in full",
        interface(key.mode),
        start.elapsed().as_millis(),
        STYLE_DOCS_REUSED.swap(0, Ordering::Relaxed),
        STYLE_DOCS_PARSED.swap(0, Ordering::Relaxed),
        RESTYLES_SKIPPED.swap(0, Ordering::Relaxed),
        PAGES_QUICK.swap(0, Ordering::Relaxed),
        PAGES_FULL.swap(0, Ordering::Relaxed),
    ));
}

unsafe extern "system" fn load_styles(uri: *const c_char) {
    let Some(game) = GAME.get() else {
        return;
    };
    // SAFETY: the function this call site was verified to call.
    let original = unsafe { function!(game.address(game.build.load_styles.target) => game::LoadStyles) };
    let kept = REBUILD
        .get()
        .and_then(|key| CACHE.lock().unwrap_or_else(PoisonError::into_inner).get(key));
    let Some(styles) = kept else {
        // SAFETY: same call the game made.
        return unsafe { original(uri) };
    };
    REUSING.set(true);
    // SAFETY: verified function of this build; the dictionary is alive because we hold a reference.
    unsafe {
        let set_styles = function!(game.address(game.build.set_styles) => game::SetStyles);
        set_styles(styles.0.as_ptr());
    }
}

unsafe extern "system" fn load_sub_styles(dictionary: *mut c_void, uri: *const c_void) {
    if REUSING.get() {
        return;
    }
    if let Some(game) = GAME.get() {
        // SAFETY: the function this call site was verified to call.
        let original = unsafe { function!(game.address(game.build.load_sub_styles[0].target) => game::LoadSubStyles) };
        // SAFETY: same call the game made.
        unsafe { original(dictionary, uri) };
    }
}

/// Kept styles already contain theirs; adding the new, empty ones would make them grow with every switch.
unsafe extern "system" fn add_sub_styles(collection: *mut c_void, dictionary: *mut c_void) -> i32 {
    if REUSING.get() {
        return 0;
    }
    GAME.get().map_or(0, |game| {
        // SAFETY: the function this call site was verified to call.
        let original = unsafe { function!(game.address(game.build.add_sub_styles[0].target) => game::AddSubStyles) };
        // SAFETY: same call the game made.
        unsafe { original(collection, dictionary) }
    })
}

unsafe extern "system" fn mod_styles(ui: *mut c_void, collection: *mut c_void) {
    if REUSING.get() {
        return;
    }
    if let Some(game) = GAME.get() {
        // SAFETY: the function this call site was verified to call.
        let original = unsafe { function!(game.address(game.build.mod_styles.target) => game::ModStyles) };
        // SAFETY: same call the game made.
        unsafe { original(ui, collection) };
    }
}

/// The set of UI mods changed: the styles in use get the new ones added, the other set is out of date.
unsafe extern "system" fn mod_styles_live(ui: *mut c_void, collection: *mut c_void) {
    let Some(game) = GAME.get() else {
        return;
    };
    // SAFETY: the function this call site was verified to call.
    let original = unsafe { function!(game.address(game.build.mod_styles_live.target) => game::ModStyles) };
    stop_preparing(*game, false);
    SCANS.lock().unwrap_or_else(PoisonError::into_inner).clear();
    INTACT_PAGES.lock().unwrap_or_else(PoisonError::into_inner).clear();
    clear_docs(*game);
    update_cache(|cache| cache.drop_except(game.live_styles()));
    PREPARE_SINCE.set(Some(Instant::now()));
    // SAFETY: same call the game made.
    unsafe { original(ui, collection) };
}

unsafe extern "system" fn styles_ready(canvas: *mut c_void) -> u8 {
    // The new view is created inside `original`, so re-enable restyling before it exists.
    SKIP_RESTYLE.set(false);
    let Some(game) = GAME.get() else {
        return 0;
    };
    // SAFETY: the function this call site was verified to call.
    let original = unsafe { function!(game.address(game.build.styles_ready.target) => game::StylesReady) };
    if let (false, Some(key), Some(styles)) = (REUSING.get(), REBUILD.get(), game.live_styles()) {
        styles.add_reference();
        update_cache(|cache| cache.insert(key, styles));
    }
    // SAFETY: same call the game made.
    unsafe { original(canvas) }
}

/// Captures each dependency emitted by `GetXamlDependencies` while forwarding to the game's callback.
struct ScanRecorder {
    context: *mut c_void,
    callback: game::DependencyCallback,
    deps: Vec<RecordedDependency>,
    recordable: bool,
}

unsafe extern "system" fn record_dependency(recorder: *mut c_void, uri: *const c_void, kind: i32) {
    // SAFETY: `dependency_scan` passes a live stack-allocated `ScanRecorder` as context.
    let recorder = unsafe { &mut *recorder.cast::<ScanRecorder>() };
    // SAFETY: forwards the exact arguments Noesis passed to the game's callback.
    unsafe { (recorder.callback)(recorder.context, uri, kind) };
    if recorder.recordable {
        // SAFETY: Noesis passes a valid `Uri` to the dependency callback.
        if let Some(uri) = unsafe { InlineUri::copy_from(uri) } {
            recorder.deps.push(RecordedDependency { uri, kind });
        } else {
            recorder.recordable = false;
        }
    }
}

unsafe extern "system" fn dependency_scan(
    stream: *mut c_void,
    uri: *const c_void,
    context: *mut c_void,
    callback: Option<game::DependencyCallback>,
) {
    if SKIP_SCAN.get() {
        return;
    }
    let Some(game) = GAME.get() else {
        return;
    };
    // SAFETY: the function this call site was verified to call.
    let original = unsafe { function!(game.address(game.build.dependency_scan.target) => game::DependencyScan) };
    // SAFETY: the game passes a valid `Uri` to `GetXamlDependencies`.
    let (Some(callback), Some(key)) = (callback, unsafe { uri_key(uri) }) else {
        // SAFETY: same call the game made.
        return unsafe { original(stream, uri, context, callback) };
    };
    let cached = SCANS.lock().unwrap_or_else(PoisonError::into_inner).get(&key);
    if let Some(deps) = cached {
        SCANS_REPLAYED.fetch_add(1, Ordering::Relaxed);
        for dep in deps {
            // SAFETY: replays inline `Uri` copies recorded from this build into the caller's callback.
            unsafe { callback(context, dep.uri.as_ptr(), dep.kind) };
        }
        return;
    }
    let mut recorder = ScanRecorder {
        context,
        callback,
        deps: Vec::new(),
        recordable: true,
    };
    // SAFETY: passes our stack recorder as context and forwards every callback invocation to `callback`.
    unsafe { original(stream, uri, (&raw mut recorder).cast(), Some(record_dependency)) };
    if recorder.recordable {
        SCANS
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(key, recorder.deps);
    }
}

/// Skips restyling the doomed old view during a rebuild and unsubscribes it from the new dictionary.
unsafe extern "system" fn restyle_view(host: *mut c_void, styles: *mut c_void, args: *const c_void) {
    let Some(game) = GAME.get() else {
        return;
    };
    if SKIP_RESTYLE.get() {
        RESTYLES_SKIPPED.fetch_add(1, Ordering::Relaxed);
        // SAFETY: `host` is the live old view and `styles` is the new dictionary it just subscribed to.
        let unsubscribe =
            unsafe { function!(game.address(game.build.unsubscribe_styles.target) => game::UnsubscribeStyles) };
        // SAFETY: removes the old view from `styles`'s change delegate; later duplicate removal in `~View` is a no-op.
        unsafe { unsubscribe(host, styles) };
        return;
    }
    // SAFETY: the function this call site was verified to call.
    let original = unsafe { function!(game.address(game.build.restyle_view.target) => game::RestyleView) };
    // SAFETY: same call the game made.
    unsafe { original(host, styles, args) };
}

/// Enables XAML document caching for pages and nested dictionaries loaded during `restoreState`.
unsafe extern "system" fn restore_state(machine: *mut c_void, snapshot: *mut c_void) {
    let Some(game) = GAME.get() else {
        return;
    };
    // SAFETY: the function this call site was verified to call.
    let original = unsafe { function!(game.address(game.build.restore_state.target) => game::RestoreState) };
    let start = Instant::now();
    let previous = RESTORING.replace(true);
    // SAFETY: same call the game made.
    unsafe { original(machine, snapshot) };
    RESTORING.set(previous);
    if !previous {
        // Free style-only documents once both interface modes are cached and `restore_state` has promoted any shared ones.
        if HAS_STYLE_DOCS.load(Ordering::Relaxed) && CACHE.lock().unwrap_or_else(PoisonError::into_inner).len() >= 2 {
            clear_style_docs(*game);
        }
        log::line(format_args!(
            "pages restored in {} ms; docs: {} reused, {} parsed; scans replayed: {}",
            start.elapsed().as_millis(),
            DOCS_REUSED.swap(0, Ordering::Relaxed),
            DOCS_PARSED.swap(0, Ordering::Relaxed),
            SCANS_REPLAYED.swap(0, Ordering::Relaxed),
        ));
    }
}

/// Reuses or records a heap-backed parsed XAML document during `restoreState` and `rebuild`.
unsafe extern "system" fn parse_xaml_text(stack_parser: *mut c_void, stream: *mut c_void) {
    let Some(game) = GAME.get() else {
        return;
    };
    // SAFETY: the function this call site was verified to call.
    let original = unsafe { function!(game.address(game.build.parse_xaml_text.target) => game::ParseXamlText) };
    let doc_kind = if RESTORING.get() || (REBUILD.get().is_some() && !SKIP_RESTYLE.get()) {
        DocKind::Page
    } else if REBUILD.get().is_some() {
        DocKind::Style
    } else {
        // SAFETY: same call the game made.
        return unsafe { original(stack_parser, stream) };
    };
    // SAFETY: `parser_ctor` stored the caller's live `Uri*` at `+0`.
    let uri = unsafe { read::<*const c_void>(stack_parser, xaml_doc::URI_PTR) };
    // SAFETY: `uri` is a live Noesis `Uri`.
    let Some(key) = (unsafe { uri_key(uri) }) else {
        // SAFETY: same call the game made.
        return unsafe { original(stack_parser, stream) };
    };
    match DOCS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .checkout(&key, doc_kind)
    {
        Checkout::Hit(doc) => {
            match doc_kind {
                DocKind::Page => DOCS_REUSED.fetch_add(1, Ordering::Relaxed),
                DocKind::Style => STYLE_DOCS_REUSED.fetch_add(1, Ordering::Relaxed),
            };
            ACTIVE_DOCS.with_borrow_mut(|stack| stack.push(ActiveDoc { stack_parser, doc, key }));
            return;
        }
        Checkout::Busy => {
            // Re-entrant parse of a document already in use: parse into the game's own stack parser.
            // SAFETY: same call the game made.
            return unsafe { original(stack_parser, stream) };
        }
        Checkout::Miss => {}
    }
    // Parse into heap storage so the AST survives after `LoadXaml` destroys its empty stack parser.
    let storage = DocStorage::allocate();
    let doc = CachedDoc::new(storage);
    // SAFETY: `storage` is 16-byte aligned and sized for `XamlParser`; `uri` and `stream` are live.
    let root = unsafe {
        let ctor = function!(game.address(game.build.parser_ctor.target) => game::ParserCtor);
        ctor(doc.as_ptr(), uri, 1);
        original(doc.as_ptr(), stream);
        let root = read::<*const c_void>(doc.as_ptr(), xaml_doc::ROOT);
        ptr::write(doc.as_ptr().byte_add(xaml_doc::URI_PTR).cast(), ptr::null::<c_void>());
        root
    };
    if root.is_null() {
        destroy_doc(*game, doc);
        return;
    }
    let replaced = DOCS
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .insert_checked_out(key.clone(), doc, doc_kind);
    if let Some(old) = replaced {
        destroy_doc(*game, old);
    }
    match doc_kind {
        DocKind::Page => DOCS_PARSED.fetch_add(1, Ordering::Relaxed),
        DocKind::Style => {
            HAS_STYLE_DOCS.store(true, Ordering::Relaxed);
            STYLE_DOCS_PARSED.fetch_add(1, Ordering::Relaxed)
        }
    };
    ACTIVE_DOCS.with_borrow_mut(|stack| stack.push(ActiveDoc { stack_parser, doc, key }));
}

/// Checks a cached document back in and nulls transient pointers even on early exit.
struct DocCheckinGuard {
    game: Game,
    active: ActiveDoc,
}

impl Drop for DocCheckinGuard {
    fn drop(&mut self) {
        // SAFETY: `doc` is checked out exclusively to this frame; clear the caller `Uri*` and reader cursor.
        unsafe {
            ptr::write(
                self.active.doc.as_ptr().byte_add(xaml_doc::URI_PTR).cast(),
                ptr::null::<c_void>(),
            );
            ptr::write(
                self.active.doc.as_ptr().byte_add(xaml_doc::CURSOR).cast(),
                ptr::null_mut::<c_void>(),
            );
        }
        let evicted = DOCS
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .checkin(&self.active.key, self.active.doc);
        if let Some(doc) = evicted {
            destroy_doc(self.game, doc);
        }
    }
}

/// Feeds the checked-out cached document to `build_objects` instead of the empty stack parser.
unsafe extern "system" fn build_xaml_objects(
    out: *mut *mut c_void,
    stack_parser: *mut c_void,
    component: *mut c_void,
    uri: *const c_void,
    flag: u8,
) -> *mut *mut c_void {
    let Some(game) = GAME.get() else {
        return out;
    };
    // SAFETY: the function this call site was verified to call.
    let original = unsafe { function!(game.address(game.build.build_xaml_objects.target) => game::BuildXamlObjects) };
    let active = ACTIVE_DOCS.with_borrow_mut(|stack| {
        if stack.last().is_some_and(|top| top.stack_parser == stack_parser) {
            stack.pop()
        } else {
            None
        }
    });
    let Some(active) = active else {
        // SAFETY: same call the game made.
        return unsafe { original(out, stack_parser, component, uri, flag) };
    };
    let doc_ptr = active.doc.as_ptr();
    let _guard = DocCheckinGuard { game: *game, active };
    // SAFETY: `uri` is live for the duration of `original`; `doc_ptr` is an intact, checked-out `XamlParser`.
    unsafe {
        ptr::write(doc_ptr.byte_add(xaml_doc::URI_PTR).cast(), uri);
        ptr::write(doc_ptr.byte_add(xaml_doc::CURSOR).cast(), ptr::null_mut::<c_void>());
        original(out, doc_ptr, component, uri, flag)
    }
}

unsafe extern "system" fn canvas_update(canvas: *mut c_void, time: *const c_void) {
    let Some(game) = GAME.get() else {
        return;
    };
    // SAFETY: the function this call site was verified to call.
    let original = unsafe { function!(game.address(game.build.canvas_update.target) => game::CanvasUpdate) };
    // SAFETY: same call the game made.
    unsafe { original(canvas, time) };
    if CONFIG.get().is_none_or(|config| config.preparse_other_mode) {
        PREPARING.with_borrow_mut(|batch| prepare(*game, batch));
    }
}

/// Does this frame's share of preparing the styles of the other interface.
fn prepare(game: Game, slot: &mut Option<Coordinator>) {
    let Some(batch) = slot else {
        if PREPARE_SINCE
            .get()
            .is_some_and(|since| since.elapsed() >= PREPARE_AFTER)
        {
            PREPARE_SINCE.set(None);
            let kept = CACHE.lock().unwrap_or_else(PoisonError::into_inner).only_key();
            // SAFETY: functions of this build that match the types.
            *slot = kept.map(|key| unsafe {
                Coordinator::start(
                    Key {
                        mode: if key.mode == GAMEPAD { 0 } else { GAMEPAD },
                        ..key
                    },
                    WorkerFns {
                        uri_ctor: function!(game.address(game.build.uri_ctor.target) => game::UriCtor),
                        parser_ctor: function!(game.address(game.build.parser_ctor.target) => game::ParserCtor),
                        parse_text: function!(game.address(game.build.parse_xaml_text.target) => game::ParseXamlText),
                    },
                )
            });
        }
        return;
    };
    receive_docs(game, batch, !batch.files.is_cancelled());
    if let Some(uri) = batch.files.next_uri() {
        let start = Instant::now();
        let scan = SKIP_SCAN.replace(true);
        // SAFETY: the constructor of this build, and the game's own provider on its UI thread.
        let bytes = unsafe {
            RawUri::new(
                function!(game.address(game.build.uri_ctor.target) => game::UriCtor),
                &uri,
            )
            .and_then(|raw| read_file(game.global(game.build.xaml_provider), raw.as_ptr()))
        };
        SKIP_SCAN.set(scan);
        if let Some(bytes) = bytes {
            let parse = !DOCS
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .contains(uri.as_bytes());
            batch.submit(Job { uri, bytes, parse }, start.elapsed().as_micros());
        }
    }
    if batch.files.is_done() {
        if !batch.files.is_cancelled() {
            log::line(format_args!("{}", batch.summary()));
        }
        *slot = None;
    }
}

/// Keeps or destroys the documents that the worker has finished.
fn receive_docs(game: Game, batch: &mut Coordinator, keep: bool) {
    while let Some(finished) = batch.files.receive() {
        let Some(doc) = finished.doc else { continue };
        // SAFETY: a parser object that only we own.
        let rejected = unsafe { read::<*const c_void>(doc.as_ptr(), xaml_doc::ROOT) }.is_null();
        let unwanted = if keep && !rejected {
            HAS_STYLE_DOCS.store(true, Ordering::Relaxed);
            batch.note_cached();
            DOCS.lock().unwrap_or_else(PoisonError::into_inner).insert_idle(
                finished.uri.into_bytes().into(),
                doc,
                DocKind::Style,
            )
        } else {
            Some(doc)
        };
        if let Some(doc) = unwanted {
            destroy_doc(game, doc);
        }
    }
}

/// Ends the background batch. `keep` says whether what is ready may still be used.
fn stop_preparing(game: Game, keep: bool) {
    PREPARE_SINCE.set(None);
    PREPARING.with_borrow_mut(|slot| {
        if let Some(batch) = slot {
            receive_docs(game, batch, keep && !batch.files.is_cancelled());
            batch.files.cancel();
        }
    });
}

/// Guards the game against its own crash when switches follow each other quickly.
///
/// The tooltip manager subscribes to the canvas of the current UI. It should unsubscribe before that canvas is destroyed,
/// but quick switching can skip that. When it then connects to the next canvas, the game looks for the old subscription in
/// freed memory. Here such a subscription is dropped, and the reset that was skipped is done first.
unsafe extern "system" fn tooltips_init(manager: *mut c_void) {
    let Some(game) = GAME.get() else {
        return;
    };
    // SAFETY: the game passes its live tooltip manager, and it connects to a live canvas now.
    unsafe {
        if has_lost_subscription(manager, game.address(game.build.unsubscribe)) {
            ptr::write(
                manager.byte_add(tooltips::SUBSCRIPTION).cast(),
                ptr::null_mut::<c_void>(),
            );
            let reset = function!(game.address(game.build.tooltips_reset.target) => game::Tooltips);
            reset(manager);
            log::line(format_args!("dropped a tooltip subscription to a UI that is gone"));
        }
    }
    // SAFETY: the function this call site was verified to call.
    let original = unsafe { function!(game.address(game.build.tooltips_init.target) => game::Tooltips) };
    // SAFETY: same call the game made.
    unsafe { original(manager) };
}

/// Whether `manager` is subscribed to something other than its current canvas.
///
/// Never reads the list it subscribed to, unless that is the one of the current canvas. A new canvas can have the address
/// of a destroyed one, so the entry must be there too.
///
/// # Safety
/// `manager` must be a tooltip manager with a live canvas.
unsafe fn has_lost_subscription(manager: *mut c_void, unsubscribe: usize) -> bool {
    // SAFETY: caller. The entries are read within the length of the list.
    unsafe {
        let subscription: *mut c_void = read(manager, tooltips::SUBSCRIPTION);
        // Before the first connection there is a placeholder that does nothing.
        if subscription.is_null() || read::<usize>(subscription, 0) != unsubscribe {
            return false;
        }
        let owner: *mut c_void = read(manager, tooltips::CANVAS_OWNER);
        let canvas: *mut c_void = read(owner, tooltips::CANVAS);
        let list = canvas.byte_add(tooltips::CANVAS_LIST);
        if read::<*mut c_void>(subscription, tooltips::SUBSCRIBED_LIST) != list {
            return true;
        }
        let handle: u64 = read(subscription, tooltips::SUBSCRIBED_HANDLE);
        let entries: *mut c_void = read(list, tooltips::LIST_ENTRIES);
        let length = usize::try_from(read::<i32>(list, tooltips::LIST_LENGTH)).unwrap_or(0);
        entries.is_null()
            || !(0..length).any(|index| {
                let entry = entries.byte_add(index.wrapping_mul(tooltips::ENTRY_SIZE));
                read::<u64>(entry, tooltips::ENTRY_HANDLE) == handle
            })
    }
}

/// Stands in for the built page. The caller only checks it for null and releases it through the interface at +0x18.
#[repr(C)]
struct CheckedPage {
    unused: [usize; 3],
    counted: &'static [Method; 8],
}

unsafe extern "system" fn ignore(_: *mut c_void) -> i32 {
    0
}

static CHECKED_PAGE: CheckedPage = CheckedPage {
    unused: [0; 3],
    counted: &[ignore; 8],
};

unsafe extern "system" fn page_check(out: *mut *const c_void, uri: *const c_void) -> *mut *const c_void {
    let Some(game) = GAME.get() else {
        return out;
    };
    // SAFETY: the function this call site was verified to call.
    let original = unsafe { function!(game.address(game.build.page_check.target) => game::PageCheck) };
    let scan = SKIP_SCAN.replace(true);
    // SAFETY: the game passes a valid URI.
    let key = unsafe { uri_key(uri) };
    let result = if key.is_some_and(|key| is_known_intact(*game, key, uri)) {
        PAGES_QUICK.fetch_add(1, Ordering::Relaxed);
        // SAFETY: the game's out-pointer for the page.
        unsafe { ptr::write(out, (&raw const CHECKED_PAGE).cast()) };
        out
    } else {
        // Missing, broken or unusual: the game decides, and reports it as usual.
        PAGES_FULL.fetch_add(1, Ordering::Relaxed);
        // SAFETY: same call the game made.
        unsafe { original(out, uri) }
    };
    SKIP_SCAN.set(scan);
    result
}

/// Whether the page at `uri`, whose text is `key`, is intact. Each page is only read once.
fn is_known_intact(game: Game, key: Box<[u8]>, uri: *const c_void) -> bool {
    let known = || INTACT_PAGES.lock().unwrap_or_else(PoisonError::into_inner);
    if known().contains(&key) {
        return true;
    }
    // SAFETY: the game's provider and the URI it passed.
    let page = unsafe { read_file(game.global(game.build.xaml_provider), uri) };
    let intact = page.is_some_and(|page| xaml::is_intact_page(&page));
    if intact {
        known().insert(key);
    }
    intact
}

/// Reads a UI file through the game.
///
/// # Safety
/// `provider` must be null or the game's XAML provider, and `uri` a Noesis URI.
unsafe fn read_file(provider: *mut c_void, uri: *const c_void) -> Option<Vec<u8>> {
    /// Largest page worth checking ourselves.
    const LIMIT: u32 = 16 << 20;
    type Open = unsafe extern "system" fn(*mut c_void, *mut *mut c_void, *const c_void) -> *mut c_void;
    type Length = unsafe extern "system" fn(*mut c_void) -> u32;
    type Read = unsafe extern "system" fn(*mut c_void, *mut c_void, u32) -> u32;
    type Close = unsafe extern "system" fn(*mut c_void);

    if provider.is_null() {
        return None;
    }
    // SAFETY: the calls the game itself makes on its provider and streams, in the same order.
    unsafe {
        let mut stream = ptr::null_mut();
        virtual_function::<Open>(provider, 0x28)(provider, &raw mut stream, uri);
        if stream.is_null() {
            return None;
        }
        let length = virtual_function::<Length>(stream, 0x38)(stream);
        let mut file = Vec::new();
        if length <= LIMIT {
            file.resize(length as usize, 0);
            let done = virtual_function::<Read>(stream, 0x40)(stream, file.as_mut_ptr().cast(), length);
            file.truncate(done as usize);
        }
        virtual_function::<Close>(stream, 0x48)(stream);
        // Streams are counted at +8; the last reference destroys them through +0x20.
        let references = AtomicU32::from_ptr(stream.byte_add(8).cast());
        // loom: the count is a field of the game's object, and other game code changes it too.
        if references.fetch_sub(1, Ordering::AcqRel) == 1 {
            virtual_function::<Close>(stream, 0x20)(stream);
        }
        (file.len() == length as usize).then_some(file)
    }
}

#[cfg(test)]
#[allow(clippy::arithmetic_side_effects, reason = "an overflow should fail the test")]
mod stand_in;

#[cfg(test)]
#[allow(clippy::arithmetic_side_effects, reason = "an overflow should fail the test")]
mod tests {
    use super::*;
    use windows_sys::Win32::System::LibraryLoader::{DONT_RESOLVE_DLL_REFERENCES, LoadLibraryExW};

    /// Maps the real executable without running it and installs the mod into that copy.
    #[test]
    #[ignore = "needs GAME_EXE, the path to bg3_dx11.exe or bg3.exe"]
    fn installs_into_the_real_executable() {
        let path = std::env::var("GAME_EXE").expect("set GAME_EXE");
        let name: Vec<u16> = path.encode_utf16().chain([0]).collect();
        // SAFETY: maps the image only; its code never runs.
        let base = unsafe { LoadLibraryExW(name.as_ptr(), ptr::null_mut(), DONT_RESOLVE_DLL_REFERENCES) } as usize;
        assert_ne!(base, 0);
        // SAFETY: a mapped image starts with its headers.
        let build = unsafe { crate::identify(base) }.unwrap_or_else(|error| panic!("{error}"));
        // The patterns must find the same addresses that are listed.
        // SAFETY: a mapped image that stays loaded and does not run.
        let code = unsafe { crate::locate::code_of(base) }.unwrap();
        for (name, rva) in crate::locate::find(&code, crate::patterns::PATTERNS) {
            println!("target {name}: {rva:#x}");
        }
        let located = game::Build::locate(&code, build.timestamp, build.image_size);
        assert_eq!(
            located
                .map(|found| Build {
                    name: build.name,
                    ..found
                })
                .as_ref(),
            Ok(build)
        );
        let target = |site: &game::CallSite| {
            let at = base + site.at as usize;
            // SAFETY: inside the mapped image.
            patch::call_target(at, unsafe { ptr::read_unaligned(at as *const [u8; 5]) }).unwrap()
        };
        let sites = build.call_sites();
        for site in &sites {
            assert_eq!(target(site), base + site.target as usize);
        }
        // A reload rewrites these spans as a whole, so they must be small and contain no other call that changes.
        for sequence in build.sequences() {
            let span = patch::span(0, &sequence);
            assert!(span.len() < 0x1000, "{span:x?}");
            let inside: Vec<_> = sites.iter().filter(|site| span.contains(&(site.at as usize))).collect();
            assert!(inside.iter().all(|site| sequence.contains(site)) && inside.len() == sequence.len());
        }
        let install_once = || {
            // SAFETY: the build matches and nothing runs in the image.
            assert_eq!(unsafe { install(build, base) }, Ok(()));
            let reached: Vec<usize> = sites
                .iter()
                // SAFETY: a stub holds its destination after the 6-byte jump.
                .map(|site| unsafe { ptr::read_unaligned((target(site) + 6) as *const usize) })
                .collect();
            assert_eq!(reached.first(), Some(&(rebuild as game::Rebuild as usize)));
            assert_eq!(reached.last(), Some(&(tooltips_init as game::Tooltips as usize)));
        };
        #[cfg(feature = "debug-tools")]
        // SAFETY: a private mapping that only `install` changes.
        unsafe {
            crate::hot::assert_reversible(base, build.image_size as usize, install_once);
        }
        #[cfg(not(feature = "debug-tools"))]
        install_once();
        // SAFETY: as above.
        assert!(unsafe { install(build, base) }.is_err());
    }

    /// Lays out a tooltip manager and its canvas as the game does.
    #[test]
    fn finds_lost_tooltip_subscriptions() {
        const UNSUBSCRIBE: usize = 0x1234;
        /// Subscribed to the canvas that is current, or that had its address.
        const HERE: usize = 0;
        /// An address that cannot be read.
        const ELSEWHERE: usize = 1;

        // Two entries, with handles 5 and 7.
        let mut entries = [0_usize; 18];
        entries[8] = 5;
        entries[17] = 7;
        let number = ptr::without_provenance::<c_void>;
        let check = |function: usize, target: usize, handle: usize, entries: *const c_void| {
            let length = if entries.is_null() { 0 } else { 2 << 32 };
            let canvas: [*const c_void; 14] = core::array::from_fn(|index| match index {
                12 => entries,
                13 => number(length),
                _ => ptr::null(),
            });
            let canvas = (&raw const canvas).cast::<c_void>();
            let owner: [*const c_void; 11] =
                core::array::from_fn(|index| if index == 10 { canvas } else { ptr::null() });
            let target = if target == HERE {
                canvas.wrapping_byte_add(tooltips::CANVAS_LIST)
            } else {
                number(target)
            };
            let subscription = [number(function), ptr::null(), ptr::null(), target, number(handle)];
            let manager: [*const c_void; 14] = core::array::from_fn(|index| match index {
                1 if function != 0 => (&raw const subscription).cast(),
                13 => (&raw const owner).cast(),
                _ => ptr::null(),
            });
            // SAFETY: laid out like the game's object.
            unsafe { has_lost_subscription((&raw const manager).cast_mut().cast(), UNSUBSCRIBE) }
        };
        let filled = (&raw const entries).cast();
        assert!(!check(0, HERE, 0, filled), "not subscribed");
        assert!(!check(0x99, ELSEWHERE, 0, filled), "placeholder");
        assert!(!check(UNSUBSCRIBE, HERE, 5, filled), "first entry");
        assert!(!check(UNSUBSCRIBE, HERE, 7, filled), "last entry");
        assert!(check(UNSUBSCRIBE, HERE, 6, filled), "new canvas at the same address");
        assert!(
            check(UNSUBSCRIBE, HERE, 5, ptr::null()),
            "the same, and nothing subscribed yet"
        );
        assert!(
            check(UNSUBSCRIBE, ELSEWHERE, 5, filled),
            "destroyed canvas, must not be read"
        );
    }

    /// The game reads the vtable pointer at +0x18 of the stand-in and calls its slot at +0x20.
    #[test]
    fn stand_in_page_can_be_released() {
        let page = (&raw const CHECKED_PAGE).cast::<c_void>().cast_mut();
        // SAFETY: what the caller of `page_check` does.
        let result = unsafe {
            let counted = page.byte_add(0x18);
            virtual_function::<Method>(counted, 0x20)(counted)
        };
        assert_eq!(result, 0);
        assert_eq!(CHECKED_PAGE.unused, [0; 3]);
    }
}
