//! Addresses for each supported game executable (`bg3_dx11.exe` and `bg3.exe` 4.78.54.485).

/// Addresses used by `lookup`.
#[derive(Clone, Copy)]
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

/// Addresses used by `module`.
#[derive(Clone, Copy)]
pub(crate) struct Module {
    pub(crate) check: usize,
    pub(crate) tags: usize,
    pub(crate) slow: [usize; 2],
    pub(crate) localization: (usize, usize),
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
#[derive(Clone, Copy)]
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
#[derive(Clone, Copy)]
pub(crate) struct Streaming {
    pub(crate) ready: usize,
    pub(crate) menu: usize,
    pub(crate) prepare_running: usize,
    pub(crate) get_value: usize,
    pub(crate) timer_starts: [usize; 2],
}

/// All executable-specific addresses for one supported game binary.
#[derive(Clone, Copy)]
pub(crate) struct Build {
    pub(crate) name: &'static str,
    pub(crate) timestamp: u32,
    pub(crate) image_size: u32,
    pub(crate) worker_limit: usize,
    /// Import table RVAs ordered as `image::Import`.
    pub(crate) imports: [usize; 7],
    pub(crate) client: usize,
    /// `(lower, decode)`
    pub(crate) letters: (usize, usize),
    pub(crate) lookup: Lookup,
    pub(crate) module: Module,
    /// `(search, not_found)`
    pub(crate) nodes: (usize, usize),
    /// `(start_call, start)`
    pub(crate) nvidia: (usize, usize),
    pub(crate) collect_scripts: usize,
    pub(crate) stats: Stats,
    /// `(call, compile)`
    pub(crate) story: (usize, usize),
    pub(crate) streaming: Streaming,
    /// `(start, found, added)`
    pub(crate) strings: (usize, usize, usize),
    /// `(callback_entry, cleanup, allocator)`
    pub(crate) threads: (usize, usize, usize),
    /// `(limit, server_call, client_call)`
    pub(crate) ticks: (usize, usize, usize),
}

pub(crate) const DX11: Build = Build {
    name: "bg3_dx11.exe 4.78.54.485",
    timestamp: 0x6afd_b17e,
    image_size: 0x065b_6000,
    worker_limit: 0x410_7265,
    imports: [
        0x524_b4d0, // GetFileAttributesW
        0x524_b3d8, // MapViewOfFile
        0x524_b3d0, // UnmapViewOfFile
        0x524_b590, // CloseHandle
        0x524_b4f8, // CreateFileW
        0x524_b3e0, // CreateFileMappingW
        0x524_b270, // ReadFile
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
    module: Module {
        check: 0x18b_50ed,
        tags: 0x58a_32e0,
        slow: [0x549_b770, 0x549_a560],
        localization: (0x18b_c43d, 0x18b_6300),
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
    nvidia: (0x407_1b12, 0x40b_d270),
    collect_scripts: 0x396_c480,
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
        get_value: 0x45e_eb80,
        timer_starts: [0x488_dc9f, 0x488_dd62],
    },
    strings: (0x419_513e, 0x419_5388, 0x419_53fa),
    threads: (0x529_6f98, 0x4e6_6390, 0x604_c130),
    ticks: (0x412_2c60, 0x5e_4ed7, 0x3f7_75c9),
};

pub(crate) const VULKAN: Build = Build {
    name: "bg3.exe 4.78.54.485",
    timestamp: 0x6aff_07e4,
    image_size: 0x0684_0000,
    worker_limit: 0x413_d6a5,
    imports: [
        0x526_2430, // GetFileAttributesW
        0x526_23e8, // MapViewOfFile
        0x526_23e0, // UnmapViewOfFile
        0x526_2550, // CloseHandle
        0x526_24c8, // CreateFileW
        0x526_23f0, // CreateFileMappingW
        0x526_2240, // ReadFile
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
    module: Module {
        check: 0x18b_651d,
        tags: 0x58b_7e90,
        slow: [0x54b_03b0, 0x54a_f1a0],
        localization: (0x18b_d86d, 0x18b_7730),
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
    nvidia: (0x407_854b, 0x40d_8ed0),
    collect_scripts: 0x396_c3e0,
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
        get_value: 0x460_8fa0,
        timer_starts: [0x48a_80bf, 0x48a_8182],
    },
    strings: (0x41c_b65e, 0x41c_b8a8, 0x41c_b91a),
    threads: (0x52a_e340, 0x4e7_c0d0, 0x62d_58e0),
    ticks: (0x415_9220, 0x5e_5e47, 0x3f7_a748),
};

const BUILDS: [&Build; 2] = [&DX11, &VULKAN];

impl Build {
    /// Returns the supported build matching `timestamp` and `image_size`.
    pub(crate) fn find(timestamp: u32, image_size: u32) -> Option<&'static Self> {
        BUILDS
            .into_iter()
            .find(|build| build.timestamp == timestamp && build.image_size == image_size)
    }
}
