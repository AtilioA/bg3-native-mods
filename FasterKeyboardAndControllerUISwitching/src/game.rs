//! Addresses, layouts and entry points of the supported game builds.

use core::ffi::{c_char, c_void};

use crate::{
    locate::{self, Code},
    patterns::PATTERNS,
};

/// Address relative to the start of the executable.
pub type Rva = u32;

/// A `call rel32` instruction and the function it must point at before we redirect it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CallSite {
    /// Address of the `call` instruction.
    pub at: Rva,
    /// The function it calls in the vanilla game.
    pub target: Rva,
}

/// Everything that differs between executables.
#[derive(Debug, PartialEq, Eq)]
pub struct Build {
    /// Shown in the log.
    pub name: &'static str,
    /// Link time from the PE header.
    pub timestamp: u32,
    /// Image size from the PE header.
    pub image_size: u32,
    /// `GameUI` rebuild, after first load and after every teardown.
    pub rebuild: [CallSite; 2],
    /// Loads the base styles of one interface mode; only in the rebuild.
    pub load_styles: CallSite,
    /// Loads the theme, colour and library styles; only in the rebuild.
    pub load_sub_styles: [CallSite; 3],
    /// Adds those three to the base styles; only in the rebuild.
    pub add_sub_styles: [CallSite; 3],
    /// Adds the styles of UI mods during the rebuild.
    pub mod_styles: CallSite,
    /// The same, when the mod list changes while the game runs.
    pub mod_styles_live: CallSite,
    /// First step after all styles are in place.
    pub styles_ready: CallSite,
    /// Builds a mod's page only to see whether that works.
    pub page_check: CallSite,
    /// Extra parse on every file open that only announces images and fonts.
    pub dependency_scan: CallSite,
    /// Walks a live view's tree when application resources change.
    pub restyle_view: CallSite,
    /// Unsubscribes a view from a style dictionary's change event (not redirected, called by `restyle_view`).
    pub unsubscribe_styles: CallSite,
    /// Restores active UI pages after a rebuild.
    pub restore_state: CallSite,
    /// Parses a XAML text stream into a parser/document object inside `LoadXaml`.
    pub parse_xaml_text: CallSite,
    /// Builds Noesis objects from a parsed XAML document inside `LoadXaml`.
    pub build_xaml_objects: CallSite,
    /// Constructs a `XamlParser` object (not redirected, called on document cache miss).
    pub parser_ctor: CallSite,
    /// Destroys a `XamlParser` object (not redirected, called on document cache eviction).
    pub parser_dtor: CallSite,
    /// Per-frame `MainCanvas::Update` call inside `GameUI::Update` (drives idle pre-parsing, 1 file/frame).
    pub canvas_update: CallSite,
    /// Constructs a `Noesis::Uri` from a C string (not redirected, called for pre-parse file opens).
    pub uri_ctor: CallSite,
    /// Connects the tooltip manager to the current UI, on the first frame after a rebuild.
    pub tooltips_init: CallSite,
    /// Function that disconnects the tooltip manager from the previous UI.
    pub tooltips_reset: CallSite,
    /// What the tooltip manager's subscription runs to unsubscribe.
    pub unsubscribe: Rva,
    /// Function that makes a dictionary the application's styles.
    pub set_styles: Rva,
    /// First bytes of that function.
    pub set_styles_bytes: [u8; 11],
    /// Global: the application's styles.
    pub live_styles: Rva,
    /// Global: opens UI files.
    pub xaml_provider: Rva,
    /// Global: game settings.
    pub settings: Rva,
}

const fn call(at: Rva, target: Rva) -> CallSite {
    CallSite { at, target }
}

const SET_STYLES_BYTES: [u8; 11] = [0x48, 0x89, 0x5c, 0x24, 0x18, 0x57, 0xb8, 0x20, 0x00, 0x00, 0x00];

/// `mov rdx, [rcx+20h]; mov rcx, [rcx+18h]; jmp`: `unsubscribe` takes the handle and the list from a subscription.
const UNSUBSCRIBE_BYTES: [u8; 9] = [0x48, 0x8b, 0x51, 0x20, 0x48, 0x8b, 0x49, 0x18, 0xe9];

/// Known executables, both from Steam and game version 4.78.54.485. `Build::locate` handles others.
pub const BUILDS: [Build; 2] = [
    Build {
        name: "bg3_dx11.exe 4.78.54.485",
        timestamp: 0x6afd_b17e,
        image_size: 0x065b_6000,
        rebuild: [call(0x121_0b11, 0x121_2740), call(0x121_1acf, 0x121_2740)],
        load_styles: call(0x121_27b9, 0x45c_3910),
        load_sub_styles: [
            call(0x121_2edb, 0x45c_4380),
            call(0x121_2f76, 0x45c_4380),
            call(0x121_3077, 0x45c_4380),
        ],
        add_sub_styles: [
            call(0x121_2e46, 0x45c_2d10),
            call(0x121_2ec8, 0x45c_2d10),
            call(0x121_2f63, 0x45c_2d10),
        ],
        mod_styles: call(0x121_3082, 0x121_3260),
        mod_styles_live: call(0x121_03e8, 0x121_3260),
        styles_ready: call(0x121_308e, 0x20c_2780),
        page_check: call(0x20c_d256, 0x20c_ebf0),
        dependency_scan: call(0x213_3520, 0x45c_3b80),
        restyle_view: call(0x470_6101, 0x470_6120),
        unsubscribe_styles: call(0x470_60c9, 0x470_62e0),
        restore_state: call(0x121_1be4, 0x20c_53d0),
        parse_xaml_text: call(0x476_b462, 0x476_bd80),
        build_xaml_objects: call(0x476_b481, 0x476_b4c0),
        parser_ctor: call(0x476_b454, 0x476_b8d0),
        parser_dtor: call(0x476_b48c, 0x476_b7a0),
        canvas_update: call(0x121_0874, 0x20c_2fd0),
        uri_ctor: call(0x121_2861, 0x45c_1a80),
        tooltips_init: call(0x139_5ed3, 0x139_5390),
        tooltips_reset: call(0x139_5eb6, 0x139_5690),
        unsubscribe: 0x78_4720,
        set_styles: 0x470_9150,
        set_styles_bytes: SET_STYLES_BYTES,
        live_styles: 0x5f7_c790,
        xaml_provider: 0x5f7_c780,
        settings: 0x604_c1f0,
    },
    Build {
        name: "bg3.exe (Vulkan) 4.78.54.485",
        timestamp: 0x6aff_07e4,
        image_size: 0x0684_0000,
        rebuild: [call(0x121_1b81, 0x121_37a0), call(0x121_2b3f, 0x121_37a0)],
        load_styles: call(0x121_3819, 0x45d_dd30),
        load_sub_styles: [
            call(0x121_3f3b, 0x45d_e7a0),
            call(0x121_3fd6, 0x45d_e7a0),
            call(0x121_40d7, 0x45d_e7a0),
        ],
        add_sub_styles: [
            call(0x121_3ea6, 0x45d_d130),
            call(0x121_3f28, 0x45d_d130),
            call(0x121_3fc3, 0x45d_d130),
        ],
        mod_styles: call(0x121_40e2, 0x121_42c0),
        mod_styles_live: call(0x121_1458, 0x121_42c0),
        styles_ready: call(0x121_40ee, 0x20c_3670),
        page_check: call(0x20c_e146, 0x20c_fae0),
        dependency_scan: call(0x213_3450, 0x45d_dfa0),
        restyle_view: call(0x472_0521, 0x472_0540),
        unsubscribe_styles: call(0x472_04e9, 0x472_0700),
        restore_state: call(0x121_2c54, 0x20c_62c0),
        parse_xaml_text: call(0x478_5882, 0x478_61a0),
        build_xaml_objects: call(0x478_58a1, 0x478_58e0),
        parser_ctor: call(0x478_5874, 0x478_5cf0),
        parser_dtor: call(0x478_58ac, 0x478_5bc0),
        canvas_update: call(0x121_18e4, 0x20c_3ec0),
        uri_ctor: call(0x121_38c1, 0x45d_bea0),
        tooltips_init: call(0x139_6f23, 0x139_63e0),
        tooltips_reset: call(0x139_6f06, 0x139_66e0),
        unsubscribe: 0x78_57c0,
        set_styles: 0x472_3570,
        set_styles_bytes: SET_STYLES_BYTES,
        live_styles: 0x620_5aa0,
        xaml_provider: 0x620_5a90,
        settings: 0x62d_59a0,
    },
];

/// Offsets inside the game's `GameUI` object (the same in both builds).
pub mod game_ui {
    /// `i32`: 0 keyboard and mouse, 1 gamepad.
    pub const MODE: usize = 0x2d88;
    /// Why the UI is being rebuilt.
    pub const RELOAD_FLAGS: usize = 0x2d96;
    /// The interface mode changed.
    pub const RELOAD_MODE_SWITCH: u8 = 0x10;
    /// Everything is reloaded, including UI mods.
    pub const RELOAD_EVERYTHING: u8 = 0x08;
}

/// Offsets inside the tooltip manager and what it points at (the same in both builds).
pub mod tooltips {
    /// The subscription to the canvas: null, or a callable whose first field is the function that unsubscribes.
    pub const SUBSCRIPTION: usize = 0x8;
    /// The list of the canvas it subscribed to, in that callable.
    pub const SUBSCRIBED_LIST: usize = 0x18;
    /// Its handle in that list, in that callable.
    pub const SUBSCRIBED_HANDLE: usize = 0x20;
    /// Object that knows the current canvas.
    pub const CANVAS_OWNER: usize = 0x68;
    /// The current canvas, in that object.
    pub const CANVAS: usize = 0x50;
    /// The list of subscriptions in a canvas. Handles start at 0 in every canvas.
    pub const CANVAS_LIST: usize = 0x58;
    /// Address of the entries, in a list.
    pub const LIST_ENTRIES: usize = 0x8;
    /// `i32`: how many entries, in a list.
    pub const LIST_LENGTH: usize = 0x14;
    /// Size of an entry.
    pub const ENTRY_SIZE: usize = 0x48;
    /// `u64`: handle, in an entry.
    pub const ENTRY_HANDLE: usize = 0x40;
}

/// Offsets inside the game settings object.
pub mod settings {
    /// `u8`: UI scaling option.
    pub const SCALING: usize = 0x34;
    /// `u8`: colour-blind option.
    pub const COLOUR_BLIND: usize = 0x780;
}

/// Layout of a Noesis `Uri` (`FixedString<512>` plus assembly split index, identical in both builds).
pub mod uri {
    /// Total byte size of a `Uri`.
    pub const SIZE: usize = 0x210;
    /// Non-zero when the string is stored inline at `TEXT`; zero when `TEXT` holds a heap pointer.
    pub const INLINE_FLAG: usize = 7;
    /// Inline character buffer (or heap pointer when `INLINE_FLAG` is zero).
    pub const TEXT: usize = 8;
    /// Inline buffer capacity including the terminating NUL.
    pub const MAX_INLINE_TEXT: usize = 0x200;
}

/// Layout of a Noesis `XamlParser` / parsed document (identical in both builds).
pub mod xaml_doc {
    /// Storage size allocated on the heap (`XamlParser` is `0x130` bytes).
    pub const STORAGE_SIZE: usize = 0x140;
    /// Pointer to the caller's `Uri` (only valid during `parse_text` / `build_objects`).
    pub const URI_PTR: usize = 0x0;
    /// Root node pointer produced by `parse_text`; null if parsing failed.
    pub const ROOT: usize = 0x8;
    /// Cursor pointer updated while `build_objects` traverses the document.
    pub const CURSOR: usize = 0x10;
}

/// `void (GameUI*)`
pub type Rebuild = unsafe extern "system" fn(*mut c_void);
/// `void (const char* uri)`
pub type LoadStyles = unsafe extern "system" fn(*const c_char);
/// `void (ResourceDictionary*, const Uri&)`
pub type LoadSubStyles = unsafe extern "system" fn(*mut c_void, *const c_void);
/// `int (Collection*, ResourceDictionary*)`
pub type AddSubStyles = unsafe extern "system" fn(*mut c_void, *mut c_void) -> i32;
/// `void (GameUI*, Collection*)`
pub type ModStyles = unsafe extern "system" fn(*mut c_void, *mut c_void);
/// `bool (MainCanvas*)`
pub type StylesReady = unsafe extern "system" fn(*mut c_void) -> u8;
/// `Ptr<FrameworkElement> (const Uri&)`, returned through the first argument
pub type PageCheck = unsafe extern "system" fn(*mut *const c_void, *const c_void) -> *mut *const c_void;
/// `void (void* context, const Uri&, XamlDependencyType)`
pub type DependencyCallback = unsafe extern "system" fn(*mut c_void, *const c_void, i32);
/// `void (Stream*, const Uri&, void* context, callback)`
pub type DependencyScan =
    unsafe extern "system" fn(*mut c_void, *const c_void, *mut c_void, Option<DependencyCallback>);
/// `void (View*, ResourceDictionary*, const NotifyDictionaryChangedEventArgs&)`
pub type RestyleView = unsafe extern "system" fn(*mut c_void, *mut c_void, *const c_void);
/// `void (View*, ResourceDictionary*)`
pub type UnsubscribeStyles = unsafe extern "system" fn(*mut c_void, *mut c_void);
/// `void (StateMachine*, Snapshot*)`
pub type RestoreState = unsafe extern "system" fn(*mut c_void, *mut c_void);
/// `void (XamlParser*, Stream*)`
pub type ParseXamlText = unsafe extern "system" fn(*mut c_void, *mut c_void);
/// `Ptr<BaseComponent> (XamlParser*, BaseComponent*, const Uri&, bool)`
pub type BuildXamlObjects =
    unsafe extern "system" fn(*mut *mut c_void, *mut c_void, *mut c_void, *const c_void, u8) -> *mut *mut c_void;
/// `XamlParser* (XamlParser*, const Uri*, bool)`
pub type ParserCtor = unsafe extern "system" fn(*mut c_void, *const c_void, u8) -> *mut c_void;
/// `void (XamlParser*)`
pub type ParserDtor = unsafe extern "system" fn(*mut c_void);
/// `void (MainCanvas*, const GameTime*)`
pub type CanvasUpdate = unsafe extern "system" fn(*mut c_void, *const c_void);
/// `Uri* (Uri*, const char*)`
pub type UriCtor = unsafe extern "system" fn(*mut c_void, *const c_char) -> *mut c_void;
/// `void (TooltipManager*)`
pub type Tooltips = unsafe extern "system" fn(*mut c_void);
/// `void (ResourceDictionary*)`
pub type SetStyles = unsafe extern "system" fn(*mut c_void);

impl Build {
    /// The build an executable with this PE header belongs to.
    #[must_use]
    pub fn find(timestamp: u32, image_size: u32) -> Option<&'static Self> {
        BUILDS
            .iter()
            .find(|build| (build.timestamp, build.image_size) == (timestamp, image_size))
    }

    /// Finds all addresses in an executable that is not in `BUILDS` by the code around them.
    ///
    /// The patterns also contain the offsets this mod relies on, so code that uses others does not match.
    ///
    /// # Errors
    /// The names of what is missing or not as expected. All of it is needed.
    pub(crate) fn locate(code: &Code, timestamp: u32, image_size: u32) -> Result<Self, Vec<&'static str>> {
        let found = locate::find(code, PATTERNS);
        let mut missing: Vec<&'static str> = PATTERNS
            .iter()
            .map(|&(name, _)| name)
            .filter(|name| !found.contains_key(name))
            .collect();
        let mut address = |name: &'static str| {
            let address = found.get(name).and_then(|&at| Rva::try_from(at).ok());
            address.unwrap_or_else(|| {
                missing.push(name);
                0
            })
        };
        let unsubscribe = address("unsubscribe");
        let set_styles = address("set_styles");
        let live_styles = address("live_styles");
        let xaml_provider = address("xaml_provider");
        let settings = address("settings");
        let mut site = |name: &'static str| {
            let site = found.get(name).and_then(|&at| code.call(at));
            let site = site.and_then(|(at, target)| Some(call(at.try_into().ok()?, target.try_into().ok()?)));
            site.unwrap_or_else(|| {
                missing.push(name);
                call(0, 0)
            })
        };
        let build = Self {
            name: "an unlisted build of the game, found by its code (experimental)",
            timestamp,
            image_size,
            rebuild: ["rebuild 0", "rebuild 1"].map(&mut site),
            load_styles: site("load_styles"),
            load_sub_styles: ["load_sub_styles 0", "load_sub_styles 1", "load_sub_styles 2"].map(&mut site),
            add_sub_styles: ["add_sub_styles 0", "add_sub_styles 1", "add_sub_styles 2"].map(&mut site),
            mod_styles: site("mod_styles"),
            mod_styles_live: site("mod_styles_live"),
            styles_ready: site("styles_ready"),
            page_check: site("page_check"),
            dependency_scan: site("dependency_scan"),
            restyle_view: site("restyle_view"),
            unsubscribe_styles: site("unsubscribe_styles"),
            restore_state: site("restore_state"),
            parse_xaml_text: site("parse_xaml_text"),
            build_xaml_objects: site("build_xaml_objects"),
            parser_ctor: site("parser_ctor"),
            parser_dtor: site("parser_dtor"),
            canvas_update: site("canvas_update"),
            uri_ctor: site("uri_ctor"),
            tooltips_init: site("tooltips_init"),
            tooltips_reset: site("tooltips_reset"),
            unsubscribe,
            set_styles,
            set_styles_bytes: SET_STYLES_BYTES,
            live_styles,
            xaml_provider,
            settings,
        };
        // Calls of the same function must agree on it, and the found functions must be the right ones.
        let same = |sites: &[CallSite]| {
            sites
                .array_windows()
                .all(|[one, other]| one.target == other.target && one.at != other.at)
        };
        // These patterns only check offsets, and belong to a function that was found in another way.
        let inside = |name: &str, function: usize| {
            let at = found.get(name).copied().unwrap_or(0);
            (function..function.saturating_add(0x100)).contains(&at)
        };
        let list_function = code.code_operand((unsubscribe as usize).saturating_add(UNSUBSCRIBE_BYTES.len()), 0);
        let checks = [
            ("list entries", inside("list entries", list_function.unwrap_or(0))),
            (
                "parser fields",
                inside("parser fields", build.parser_ctor.target as usize),
            ),
            ("uri size", inside("uri size", build.uri_ctor.target as usize)),
            ("same rebuild", same(&build.rebuild)),
            ("same load_sub_styles", same(&build.load_sub_styles)),
            ("same add_sub_styles", same(&build.add_sub_styles)),
            ("same mod_styles", same(&[build.mod_styles, build.mod_styles_live])),
            (
                "same settings",
                found.get("settings") == found.get("settings, colour-blind"),
            ),
            (
                "unsubscribe code",
                code.bytes(unsubscribe as usize) == Some(UNSUBSCRIBE_BYTES),
            ),
        ];
        missing.extend(checks.iter().filter(|(_, good)| !good).map(|&(name, _)| name));
        missing.sort_unstable();
        missing.dedup();
        if missing.is_empty() { Ok(build) } else { Err(missing) }
    }

    /// Calls of one game function whose hooks pass state on to the next one. A reload may not come in between.
    #[must_use]
    pub fn sequences(&self) -> [Vec<CallSite>; 2] {
        let styles = [
            &[self.load_styles, self.mod_styles, self.styles_ready][..],
            &self.load_sub_styles,
            &self.add_sub_styles,
        ];
        [styles.concat(), vec![self.parse_xaml_text, self.build_xaml_objects]]
    }

    /// Every call that gets redirected.
    #[must_use]
    pub fn call_sites(&self) -> Vec<CallSite> {
        [
            &self.rebuild[..],
            &self.load_sub_styles,
            &self.add_sub_styles,
            &[
                self.load_styles,
                self.mod_styles,
                self.mod_styles_live,
                self.styles_ready,
                self.page_check,
                self.dependency_scan,
                self.restyle_view,
                self.restore_state,
                self.parse_xaml_text,
                self.build_xaml_objects,
                self.canvas_update,
                self.tooltips_init,
            ],
        ]
        .concat()
    }
}
