//! Addresses in the game's executable: listed for those from Steam (`bg3_dx11.exe` and `bg3.exe` 4.78.54.485), found by
//! the code around them in others.

use std::collections::BTreeSet;

use crate::{
    image,
    locate::{self, Code},
    patterns::PATTERNS,
};

/// Addresses used by `lookup`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Lookup {
    pub(crate) find_file: usize,
    pub(crate) find_node: usize,
    pub(crate) call: usize,
    pub(crate) open_file: usize,
    pub(crate) direct_calls: [usize; 2],
    pub(crate) walk_call: usize,
    pub(crate) lock_list: usize,
    pub(crate) lock_calls: [usize; 3],
}

/// Addresses used by `folders`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Folders {
    pub(crate) file: usize,
    pub(crate) folder: usize,
    pub(crate) manager: usize,
    pub(crate) lock: usize,
    /// Import table entry.
    pub(crate) unlock: usize,
    pub(crate) has_folder: usize,
    /// `(call, function)`
    pub(crate) lists: [(usize, usize); 2],
    pub(crate) in_pak: (usize, usize),
    /// Hash of a name.
    pub(crate) hash: usize,
}

/// Addresses used by `module`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Module {
    pub(crate) check: usize,
    pub(crate) tags: usize,
    pub(crate) slow: [usize; 2],
    pub(crate) localization: (usize, usize),
    /// The first and the last call of the sound job.
    pub(crate) sound: (usize, usize),
    pub(crate) sound_end: (usize, usize),
    pub(crate) last_bank: (usize, usize),
    pub(crate) content: (usize, usize),
    pub(crate) formulas: (usize, usize),
    pub(crate) stats_end: (usize, usize),
    pub(crate) voices: (usize, usize),
    pub(crate) voices_pointer: usize,
    pub(crate) atlases: (usize, usize),
    pub(crate) atlases_pointer: usize,
    pub(crate) bank_job: usize,
    pub(crate) templates_job: usize,
    pub(crate) templates: usize,
    pub(crate) stats_job: usize,
    pub(crate) stats: usize,
}

/// Addresses used by `stats`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Stats {
    pub(crate) memset: usize,
    pub(crate) calls: [usize; 3],
    pub(crate) search: usize,
    pub(crate) text_search: usize,
    pub(crate) plain_search: (usize, usize),
    pub(crate) table: usize,
    #[cfg(test)]
    pub(crate) split: usize,
    #[cfg(test)]
    pub(crate) memcmp: usize,
    #[cfg(test)]
    pub(crate) split_imports: [usize; 3],
}

/// Addresses used by `streaming`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Streaming {
    pub(crate) ready: usize,
    pub(crate) menu: usize,
    pub(crate) prepare_running: usize,
    pub(crate) fast_travel: [usize; 2],
    pub(crate) get_value: usize,
    pub(crate) timer_starts: [usize; 2],
}

/// Addresses used by `honour`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Honour {
    /// `(call, function)`
    pub(crate) load: (usize, usize),
    pub(crate) find: usize,
    pub(crate) describe: usize,
    pub(crate) append: usize,
}

/// All executable-specific addresses for one supported game binary.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Build {
    pub(crate) name: &'static str,
    pub(crate) timestamp: u32,
    pub(crate) image_size: u32,
    /// Names of `PATTERNS` that were not found. Their addresses are 0, see `lacks`.
    pub(crate) missing: &'static [&'static str],
    pub(crate) worker_limit: usize,
    /// Import table RVAs ordered as `image::Import`.
    pub(crate) imports: [usize; 10],
    pub(crate) client: usize,
    /// `(lower, decode)`
    pub(crate) letters: (usize, usize),
    pub(crate) lookup: Lookup,
    pub(crate) folders: Folders,
    pub(crate) module: Module,
    /// `(search, not_found)`
    pub(crate) nodes: (usize, usize),
    /// Where the game's loops through all paks start, in the order of `folders::LOOPS`.
    pub(crate) pak_loops: [usize; 9],
    /// Where entries of a pak's folder move.
    pub(crate) pak_index: usize,
    /// Where two tables grow: `(textures, names)`
    pub(crate) tables: (usize, usize),
    /// Where the game makes its table of passives.
    pub(crate) passives: usize,
    /// Where the game sleeps while it waits for the first tiles of virtual textures, and the function it calls.
    pub(crate) tile_sleep: (usize, usize),
    /// Where the game looks for an object template to throw away.
    pub(crate) template_search: usize,
    /// The loop that shows screen fades: its start, and where it goes on to the next one.
    pub(crate) fade_loop: [usize; 2],
    /// Where the opacity of a screen fade reaches the UI: for everyone, and for one player.
    pub(crate) fades: [usize; 2],
    /// Where the first worker gets the time it may spin.
    pub(crate) worker_spin: usize,
    /// `(start_call, start)`
    pub(crate) nvidia: (usize, usize),
    pub(crate) collect_scripts: usize,
    pub(crate) script_step: usize,
    pub(crate) honour: Honour,
    pub(crate) stats: Stats,
    /// `(call, compile)`
    pub(crate) story: (usize, usize),
    pub(crate) streaming: Streaming,
    /// `(start, found, added)`
    pub(crate) strings: (usize, usize, usize),
    /// Where the game starts to look for a name that nobody uses anymore.
    pub(crate) name_release: usize,
    /// `(callback_entry, cleanup, allocator)`
    pub(crate) threads: (usize, usize, usize),
    /// `(limit, server_call, client_call)`
    pub(crate) ticks: (usize, usize, usize),
}

pub(crate) const DX11: Build = Build {
    name: "bg3_dx11.exe 4.78.54.485",
    timestamp: 0x6afd_b17e,
    image_size: 0x065b_6000,
    missing: &[],
    worker_limit: 0x410_7265,
    imports: [
        0x524_b4d0, // GetFileAttributesW
        0x524_b3d8, // MapViewOfFile
        0x524_b3d0, // UnmapViewOfFile
        0x524_b590, // CloseHandle
        0x524_b4f8, // CreateFileW
        0x524_b3e0, // CreateFileMappingW
        0x524_b270, // ReadFile
        0x524_b4d8, // DeleteFileW
        0x524_b248, // MoveFileExW
        0x524_b6d8, // CopyFileW
    ],
    client: 0x5fd_b270,
    letters: (0x414_8a30, 0x414_8630),
    lookup: Lookup {
        find_file: 0x418_01b0,
        find_node: 0x418_3730,
        call: 0x414_10ac,
        open_file: 0x414_1060,
        direct_calls: [0x40e_61cf, 0x40e_7cef],
        walk_call: 0x415_b683,
        lock_list: 0x412_6d80,
        lock_calls: [0x410_a252, 0x410_a3c3, 0x410_a901],
    },
    folders: Folders {
        file: 0x40e_6160,
        folder: 0x40e_6240,
        manager: 0x604_c218,
        lock: 0x412_6d10,
        unlock: 0x524_b658,
        has_folder: 0x418_1630,
        lists: [(0x40e_5e20, 0x418_1890), (0x40e_6050, 0x418_19e0)],
        in_pak: (0x417_f28e, 0x414_0f00),
        hash: 0x419_5ee0,
    },
    module: Module {
        check: 0x18b_50ed,
        tags: 0x58a_32e0,
        slow: [0x549_b770, 0x549_a560],
        localization: (0x18b_c43d, 0x18b_6300),
        sound: (0x18b_c647, 0x18b_6c90),
        sound_end: (0x18b_c788, 0x3ba_e330),
        last_bank: (0x18b_c363, 0x41f_9090),
        content: (0x18b_c4c8, 0x3bc_79b0),
        formulas: (0xed_aa11, 0xed_d840),
        stats_end: (0xee_04b2, 0xee_0980),
        voices: (0x18b_7961, 0xf7_b0e0),
        voices_pointer: 0x600_0350,
        atlases: (0x18b_c491, 0x3cc_54b0),
        atlases_pointer: 0x604_a050,
        bank_job: 0x18b_c3e0,
        templates_job: 0x18b_c3c0,
        templates: 0x18b_7e70,
        stats_job: 0x18b_c3d0,
        stats: 0x18b_7aa0,
    },
    nodes: (0x40f_b84a, 0x40f_b96b),
    pak_loops: [
        0x40e_5de7, 0x40e_6018, 0x412_f286, 0x3ec_2ec4, 0x3ec_4788, 0x3c9_4a02, 0x3bc_9005, 0x415_b65f, 0x40e_7cae,
    ],
    pak_index: 0x418_2167,
    tables: (0xf0_5f37, 0xef_0a87),
    passives: 0x7a_24c9,
    tile_sleep: (0x432_f9b2, 0x436_2020),
    template_search: 0x3f1_7efe,
    fade_loop: [0x12b_5bb0, 0x12b_5dea],
    fades: [0x12b_5bfd, 0x12b_5d5b],
    worker_spin: 0x417_679f,
    nvidia: (0x407_1b12, 0x40b_d270),
    collect_scripts: 0x396_c480,
    script_step: 0x4d7_a950,
    honour: Honour {
        load: (0x5e_7e3b, 0x184_8770),
        find: 0x3bc_9a80,
        describe: 0x3af_0ad0,
        append: 0x11b_35a0,
    },
    stats: Stats {
        memset: 0x4e6_7cca,
        calls: [0x3c7_16cb, 0x3c7_16df, 0x3c7_16f3],
        search: 0x102_ec70,
        text_search: 0x102_ea4a,
        plain_search: (0xee_0577, 0xee_4a40),
        table: 0xed_8262,
        #[cfg(test)]
        split: 0x3c7_1690,
        #[cfg(test)]
        memcmp: 0x4e6_7cd0,
        #[cfg(test)]
        split_imports: [0x524_bf80, 0x524_bf70, 0x524_c7f8],
    },
    story: (0x2aa_d862, 0x382_2bc0),
    streaming: Streaming {
        ready: 0x3d0_1a10,
        menu: 0x184_9b80,
        prepare_running: 0x424_f0c8,
        fast_travel: [0x190_53b7, 0x190_5b11],
        get_value: 0x45e_eb80,
        timer_starts: [0x488_dc9f, 0x488_dd62],
    },
    strings: (0x419_513e, 0x419_5388, 0x419_53fa),
    name_release: 0x419_5506,
    threads: (0x529_6f98, 0x4e6_6390, 0x604_c130),
    ticks: (0x412_2c60, 0x5e_4ed7, 0x3f7_75c9),
};

pub(crate) const VULKAN: Build = Build {
    name: "bg3.exe 4.78.54.485",
    timestamp: 0x6aff_07e4,
    image_size: 0x0684_0000,
    missing: &[],
    worker_limit: 0x413_d6a5,
    imports: [
        0x526_2430, // GetFileAttributesW
        0x526_23e8, // MapViewOfFile
        0x526_23e0, // UnmapViewOfFile
        0x526_2550, // CloseHandle
        0x526_24c8, // CreateFileW
        0x526_23f0, // CreateFileMappingW
        0x526_2240, // ReadFile
        0x526_2438, // DeleteFileW
        0x526_2288, // MoveFileExW
        0x526_26d8, // CopyFileW
    ],
    client: 0x626_4c10,
    letters: (0x417_ef50, 0x417_eb50),
    lookup: Lookup {
        find_file: 0x41b_66d0,
        find_node: 0x41b_9c50,
        call: 0x417_763c,
        open_file: 0x417_75f0,
        direct_calls: [0x411_c77f, 0x411_e2bf],
        walk_call: 0x419_1ba3,
        lock_list: 0x415_d310,
        lock_calls: [0x414_0692, 0x414_0803, 0x414_0d41],
    },
    folders: Folders {
        file: 0x411_c710,
        folder: 0x411_c7f0,
        manager: 0x62d_59c8,
        lock: 0x415_d2a0,
        unlock: 0x526_2640,
        has_folder: 0x41b_7b50,
        lists: [(0x411_c3d0, 0x41b_7db0), (0x411_c600, 0x41b_7f00)],
        in_pak: (0x41b_57ae, 0x417_7490),
        hash: 0x41c_c400,
    },
    module: Module {
        check: 0x18b_651d,
        tags: 0x58b_7e90,
        slow: [0x54b_03b0, 0x54a_f1a0],
        localization: (0x18b_d86d, 0x18b_7730),
        sound: (0x18b_da77, 0x18b_80c0),
        sound_end: (0x18b_dbb8, 0x3ba_e740),
        last_bank: (0x18b_d793, 0x422_f900),
        content: (0x18b_d8f8, 0x3bc_7ea0),
        formulas: (0xed_ba81, 0xed_e8b0),
        stats_end: (0xee_1522, 0xee_19f0),
        voices: (0x18b_8d91, 0xf7_c150),
        voices_pointer: 0x628_9c38,
        atlases: (0x18b_d8c1, 0x3cc_5c30),
        atlases_pointer: 0x62d_3788,
        bank_job: 0x18b_d810,
        templates_job: 0x18b_d7f0,
        templates: 0x18b_92a0,
        stats_job: 0x18b_d800,
        stats: 0x18b_8ed0,
    },
    nodes: (0x413_1c8a, 0x413_1dab),
    pak_loops: [
        0x411_c397, 0x411_c5c8, 0x416_5816, 0x3ec_56d4, 0x3ec_6f98, 0x3c9_5252, 0x3bc_94f5, 0x419_1b7f, 0x411_e27e,
    ],
    pak_index: 0x41b_8687,
    tables: (0xf0_6fa7, 0xef_1af7),
    passives: 0x7a_3569,
    tile_sleep: (0x434_9db2, 0x437_c420),
    template_search: 0x3f1_af8e,
    fade_loop: [0x12b_6c10, 0x12b_6e4a],
    fades: [0x12b_6c5d, 0x12b_6dbb],
    worker_spin: 0x41a_ccbf,
    nvidia: (0x407_854b, 0x40d_8ed0),
    collect_scripts: 0x396_c3e0,
    script_step: 0x4d9_4d70,
    honour: Honour {
        load: (0x5e_8e06, 0x184_9bb0),
        find: 0x3bc_9f70,
        describe: 0x3af_0c00,
        append: 0x11b_4610,
    },
    stats: Stats {
        memset: 0x4e7_d9ea,
        calls: [0x3c7_1f1b, 0x3c7_1f2f, 0x3c7_1f43],
        search: 0x102_fce0,
        text_search: 0x102_faba,
        plain_search: (0xee_15e7, 0xee_5ab0),
        table: 0xed_92d2,
        #[cfg(test)]
        split: 0x3c7_1ee0,
        #[cfg(test)]
        memcmp: 0x4e7_d9f0,
        #[cfg(test)]
        split_imports: [0x526_2fd0, 0x526_2fc0, 0x526_37b0],
    },
    story: (0x2aa_d772, 0x382_2af0),
    streaming: Streaming {
        ready: 0x3d0_1e60,
        menu: 0x184_afc0,
        prepare_running: 0x428_5938,
        fast_travel: [0x190_67e7, 0x190_6f41],
        get_value: 0x460_8fa0,
        timer_starts: [0x48a_80bf, 0x48a_8182],
    },
    strings: (0x41c_b65e, 0x41c_b8a8, 0x41c_b91a),
    name_release: 0x41c_ba26,
    threads: (0x52a_e340, 0x4e7_c0d0, 0x62d_58e0),
    ticks: (0x415_9220, 0x5e_5e47, 0x3f7_a748),
};

const BUILDS: [&Build; 2] = [&DX11, &VULKAN];

impl Build {
    /// Whether something was not found whose name starts with one of `names`.
    pub(crate) fn lacks(&self, names: &[&str]) -> bool {
        self.missing
            .iter()
            .any(|missing| names.iter().any(|name| missing.starts_with(name)))
    }

    /// Finds the addresses in an executable that is not listed. The patterns also contain most of the offsets and
    /// registers the fixes rely on, so code that uses others does not match.
    ///
    /// # Safety
    /// `code` must be of the mapped executable at `base`.
    #[expect(clippy::too_many_lines, reason = "one long list")]
    pub(crate) unsafe fn locate(base: usize, code: &Code, timestamp: u32, image_size: u32) -> Self {
        let found = locate::find(code, PATTERNS);
        let mut missing: BTreeSet<&'static str> = PATTERNS.iter().map(|&(name, _)| name).collect();
        missing.retain(|name| !found.contains_key(name));
        let at = |name: &str| found.get(name).copied().unwrap_or(0);
        // A call and the function it calls. Nothing if another mod already redirected it.
        let mut call = |name: &'static str| {
            code.call(at(name)).unwrap_or_else(|| {
                missing.insert(name);
                (0, 0)
            })
        };
        let lock_calls = ["lookup.lock_call 0", "lookup.lock_call 1", "lookup.lock_call 2"].map(&mut call);
        let direct_calls = ["lookup.direct_call 0", "lookup.direct_call 1"].map(&mut call);
        let stats_calls = ["stats.call 0", "stats.call 1", "stats.call 2"].map(&mut call);
        let timer_starts = ["streaming.timer_start 0", "streaming.timer_start 1"].map(&mut call);
        let fast_travel = ["streaming.fast_travel 0", "streaming.fast_travel 1"].map(&mut call);
        let (lookup_call, find_file) = call("lookup.call");
        let (walk_call, open_file) = call("lookup.walk_call");
        let (menu, ready) = call("streaming.menu");
        let (prepare_running, _) = call("streaming.prepare_running");
        let (server_call, limit) = call("ticks.server_call");
        let (client_call, _) = call("ticks.client_call");
        let (story, compile) = call("story");
        let (plain_search, plain_search_function) = call("stats.plain_search");
        let module = Module {
            check: at("module.check"),
            tags: at("module.tags"),
            slow: [at("module.slow 0"), at("module.slow 1")],
            localization: call("module.localization"),
            sound: call("module.sound"),
            sound_end: call("module.sound_end"),
            last_bank: call("module.last_bank"),
            content: call("module.content"),
            formulas: call("module.formulas"),
            stats_end: call("module.stats_end"),
            voices: call("module.voices"),
            voices_pointer: at("module.voices_pointer"),
            atlases: call("module.atlases"),
            atlases_pointer: at("module.atlases_pointer"),
            bank_job: at("module.bank_job"),
            templates_job: at("module.templates_job"),
            templates: 0,
            stats_job: at("module.stats_job"),
            stats: 0,
        };
        let nvidia = call("nvidia");
        let load = call("honour.load");
        let tile_sleep = call("tile_sleep");
        let lists = ["folders.list 0", "folders.list 1"].map(&mut call);
        let in_pak = call("folders.in_pak");
        let hash = call("tree_hash").1;
        let [textures, names] = ["tables.textures", "tables.names"].map(|name| call(name).1);
        let lock_list = lock_calls.map(|(_, function)| function)[0];
        let find_node = at("lookup.find_node");

        if fast_travel.iter().any(|&(_, target)| target != ready) {
            missing.insert("streaming.fast_travel 0");
        }

        // What is found through something else that was found.
        let mut follow = |name: &'static str, address: Option<usize>| {
            address.unwrap_or_else(|| {
                missing.insert(name);
                0
            })
        };
        // `add rcx, 18h; jmp`.
        let job = |at: usize| code.code_operand(at.checked_add(5)?, 0);
        let module = Module {
            templates: follow("module.templates_job", job(module.templates_job)),
            stats: follow("module.stats_job", job(module.stats_job)),
            ..module
        };
        // Both patterns cover all of the function, so these offsets are right.
        let (file, folder) = (at("folders.file"), at("folders.folder"));
        let inside = |start: usize, offset: usize| start.checked_add(offset).filter(|_| start != 0);
        let called = |start, offset| code.call(inside(start, offset)?).map(|(_, function)| function);
        let data = |start, offset| code.data_operand(inside(start, offset)?, 0);
        let folders = Folders {
            file,
            folder,
            manager: follow("folders.file", data(file, 0x1b)),
            lock: follow("folders.file", called(file, 0x29)),
            unlock: follow("folders.file", data(file, 0xa9)),
            has_folder: follow("folders.folder", called(folder, 0x4c)),
            lists,
            in_pak,
            hash,
        };
        let rules = at("honour.rules");
        let honour = Honour {
            load,
            find: follow("honour.rules", called(rules, 0xd3)),
            describe: follow("honour.rules", called(rules, 0x135)),
            append: follow("honour.rules", called(rules, 0x142)),
        };
        // Before changing anything, `tables` compares the code there.
        let tables = (
            follow("tables.textures", inside(textures, 0x27)),
            follow("tables.names", inside(names, 0x47)),
        );
        // `sub rsp, 28h; call`.
        let lower = at("letters");
        let decode = lower.checked_add(4).and_then(|at| code.call(at)).map(|(_, to)| to);
        let decode = follow("letters", decode);
        // `sub rsp, 28h; mov rax, [allocator]`.
        let get_allocator = at("threads.get_allocator");
        let allocator = code
            .bytes::<7>(get_allocator)
            .filter(|bytes| *bytes == [0x48, 0x83, 0xec, 0x28, 0x48, 0x8b, 0x05])
            .and_then(|_| code.data_operand(get_allocator.checked_add(7)?, 0));
        let allocator = follow("threads.get_allocator", allocator);
        let cleanup = at("threads.cleanup");
        // SAFETY: a mapped executable (caller).
        let (callback, imports) = unsafe { (image::thread_callback(base, cleanup), image::imports(base)) };
        let callback = follow("threads.callback", callback);

        // This pattern is all of the job, so it must be the one that was found.
        if at("module.bank_job body") != module.bank_job {
            missing.insert("module.bank_job body");
        }
        let mods = at("honour mods");
        if !(mods..mods.saturating_add(0x1000)).contains(&load.0) {
            missing.insert("honour mods");
        }
        // These patterns only check offsets, and belong to a function that was found in another way.
        for (name, function) in [
            ("lookup index", find_file),
            ("lookup path", find_node),
            ("stats text", plain_search_function),
            ("story osiris", compile),
            ("ticks limiter", limit),
        ] {
            if !(function..function.saturating_add(0x100)).contains(&at(name)) {
                missing.insert(name);
            }
        }
        Self {
            name: "an unlisted build of the game, found by its code (experimental)",
            timestamp,
            image_size,
            missing: missing.into_iter().collect::<Vec<_>>().leak(),
            worker_limit: at("worker_limit"),
            imports,
            client: at("client"),
            letters: (lower, decode),
            lookup: Lookup {
                find_file,
                find_node,
                call: lookup_call,
                open_file,
                direct_calls: direct_calls.map(|(at, _)| at),
                walk_call,
                lock_list,
                lock_calls: lock_calls.map(|(at, _)| at),
            },
            folders,
            module,
            nodes: (at("nodes.search"), at("nodes.not_found")),
            pak_loops: [
                "pak_loops 0",
                "pak_loops 1",
                "pak_loops 2",
                "pak_loops 3",
                "pak_loops 4",
                "pak_loops 5",
                "pak_loops 6",
                "pak_loops 7",
                "pak_loops 8",
            ]
            .map(&at),
            pak_index: at("pak_index"),
            tables,
            passives: at("passives"),
            tile_sleep,
            template_search: at("template_search"),
            fade_loop: [at("fade.start"), at("fade.next")],
            fades: [at("fade.common"), at("fade.player")],
            worker_spin: at("worker_spin"),
            nvidia,
            collect_scripts: at("collect_scripts"),
            script_step: at("script_step"),
            honour,
            stats: Stats {
                memset: stats_calls.map(|(_, function)| function)[0],
                calls: stats_calls.map(|(at, _)| at),
                search: at("stats.search"),
                text_search: at("stats.text_search"),
                plain_search: (plain_search, plain_search_function),
                table: at("stats.table"),
                #[cfg(test)]
                split: 0,
                #[cfg(test)]
                memcmp: 0,
                #[cfg(test)]
                split_imports: [0; 3],
            },
            story: (story, compile),
            streaming: Streaming {
                ready,
                menu,
                prepare_running,
                fast_travel: fast_travel.map(|(at, _)| at),
                get_value: timer_starts.map(|(_, function)| function)[0],
                timer_starts: timer_starts.map(|(at, _)| at),
            },
            strings: (at("strings.start"), at("strings.found"), at("strings.added")),
            name_release: at("name_release"),
            threads: (callback, cleanup, allocator),
            ticks: (limit, server_call, client_call),
        }
    }

    /// Returns the listed build matching `timestamp` and `image_size`.
    pub(crate) fn find(timestamp: u32, image_size: u32) -> Option<&'static Self> {
        BUILDS
            .into_iter()
            .find(|build| build.timestamp == timestamp && build.image_size == image_size)
    }
}
