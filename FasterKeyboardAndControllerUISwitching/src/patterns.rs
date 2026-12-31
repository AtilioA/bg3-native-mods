//! Written by `tools/patterns.py`, do not edit.

use crate::locate::{Address, Pattern};

/// What to find, by name. All patterns of a name that match must agree.
pub(crate) const PATTERNS: &[(&str, Pattern)] = &[
    (
        "rebuild 0",
        Pattern {
            address: Address::At(0),
            code: "e8 ?? ?? ?? ?? b9 03 00 00 00 b0 02 f0 0f b0 8f 94 2d 00 00 0f 84 ?? ?? ?? ?? 33 d2",
        },
    ),
    (
        "rebuild 0",
        Pattern {
            address: Address::At(24),
            code: "48 8b 87 90 2b 00 00 48 89 87 c8 02 00 00 48 89 87 48 03 00 00 48 8b cf e8 ?? ?? ?? ??",
        },
    ),
    (
        "rebuild 1",
        Pattern {
            address: Address::At(0),
            code: "e8 ?? ?? ?? ?? c6 87 b4 2d 00 00 04 e9 ?? ?? ?? ?? 3c 05 0f 85 ?? ?? ?? ?? 80 89 95 2d 00 00 08",
        },
    ),
    (
        "rebuild 1",
        Pattern {
            address: Address::At(24),
            code: "3b 9f 6c 08 00 00 7c c1 89 b7 6c 08 00 00 c6 87 70 08 00 00 01 48 8b cf e8 ?? ?? ?? ??",
        },
    ),
    (
        "load_styles",
        Pattern {
            address: Address::At(77),
            code: "44 8b a9 88 2d 00 00 41 83 fd 01 0f 94 85 c0 09 00 00 48 8d 99 38 05 00 00 48 89 9d d8 09 00 00 48 8b cb ff 15 ?? ?? ?? ?? 85 c0 75 0a 48 8b cb ff 15 ?? ?? ?? ?? 90 48 8d 05 ?? ?? ?? ?? 48 8d 0d ?? ?? ?? ?? 41 83 fd 01 48 0f 44 c8 e8 ?? ?? ?? ??",
        },
    ),
    (
        "load_sub_styles 0",
        Pattern {
            address: Address::At(0),
            code: "e8 ?? ?? ?? ?? b9 a8 02 00 00 e8 ?? ?? ?? ?? 48 89 85 c8 09 00 00 48 85 c0 74 0d 48 8b c8 e8 ?? ?? ?? ?? 48 8b f8 eb 03 49 8b fc 48 89 bd d0 09 00 00",
        },
    ),
    (
        "load_sub_styles 0",
        Pattern {
            address: Address::At(29),
            code: "49 8b 96 a8 2b 00 00 49 8b cf e8 ?? ?? ?? ?? 48 8d 95 40 03 00 00 49 8b 8e a8 2b 00 00 e8 ?? ?? ?? ??",
        },
    ),
    (
        "load_sub_styles 1",
        Pattern {
            address: Address::At(0),
            code: "e8 ?? ?? ?? ?? 41 83 fd 01 75 1c 48 8d 15 ?? ?? ?? ?? 48 8d 8d 50 05 00 00 e8 ?? ?? ?? ?? 48 8b f8",
        },
    ),
    (
        "load_sub_styles 1",
        Pattern {
            address: Address::At(29),
            code: "49 8b 96 b0 2b 00 00 49 8b cf e8 ?? ?? ?? ?? 48 8d 95 30 01 00 00 49 8b 8e a0 2b 00 00 e8 ?? ?? ?? ??",
        },
    ),
    (
        "load_sub_styles 2",
        Pattern {
            address: Address::At(0),
            code: "e8 ?? ?? ?? ?? 49 8b d7 49 8b ce e8 ?? ?? ?? ?? 49 8d 8e c0 00 00 00 e8 ?? ?? ?? ?? 84 c0 0f 84 ?? ?? ?? ??",
        },
    ),
    (
        "load_sub_styles 2",
        Pattern {
            address: Address::At(27),
            code: "48 8b 8d 58 05 00 00 e8 ?? ?? ?? ?? 90 48 8d 95 60 07 00 00 49 8b 8e b0 2b 00 00 e8 ?? ?? ?? ??",
        },
    ),
    (
        "add_sub_styles 0",
        Pattern {
            address: Address::At(0),
            code: "e8 ?? ?? ?? ?? b9 a8 02 00 00 e8 ?? ?? ?? ?? 48 89 85 c8 09 00 00 48 85 c0 74 0d 48 8b c8 e8 ?? ?? ?? ?? 48 8b f8 eb 03 49 8b fc 48 89 bd c8 09 00 00",
        },
    ),
    (
        "add_sub_styles 0",
        Pattern {
            address: Address::At(21),
            code: "48 8d 48 10 48 8b 01 ff 50 20 90 49 8b 96 a0 2b 00 00 49 8b cf e8 ?? ?? ?? ??",
        },
    ),
    (
        "add_sub_styles 1",
        Pattern {
            address: Address::At(0),
            code: "e8 ?? ?? ?? ?? 48 8d 95 40 03 00 00 49 8b 8e a8 2b 00 00 e8 ?? ?? ?? ?? b9 a8 02 00 00",
        },
    ),
    (
        "add_sub_styles 1",
        Pattern {
            address: Address::At(21),
            code: "48 8d 48 10 48 8b 01 ff 50 20 90 49 8b 96 a8 2b 00 00 49 8b cf e8 ?? ?? ?? ??",
        },
    ),
    (
        "add_sub_styles 2",
        Pattern {
            address: Address::At(0),
            code: "e8 ?? ?? ?? ?? 48 8d 95 30 01 00 00 49 8b 8e a0 2b 00 00 e8 ?? ?? ?? ?? 41 83 fd 01",
        },
    ),
    (
        "add_sub_styles 2",
        Pattern {
            address: Address::At(21),
            code: "48 8d 48 10 48 8b 01 ff 50 20 90 49 8b 96 b0 2b 00 00 49 8b cf e8 ?? ?? ?? ??",
        },
    ),
    (
        "mod_styles",
        Pattern {
            address: Address::At(0),
            code: "e8 ?? ?? ?? ?? 49 8d 8e c0 00 00 00 e8 ?? ?? ?? ?? 84 c0 0f 84 ?? ?? ?? ?? 41 80 be b4 2d 00 00 00",
        },
    ),
    (
        "mod_styles",
        Pattern {
            address: Address::At(25),
            code: "48 8d 95 60 07 00 00 49 8b 8e b0 2b 00 00 e8 ?? ?? ?? ?? 49 8b d7 49 8b ce e8 ?? ?? ?? ??",
        },
    ),
    (
        "mod_styles_live",
        Pattern {
            address: Address::At(0),
            code: "e8 ?? ?? ?? ?? 48 8d 8e c0 07 00 00 8b 96 88 2d 00 00 e8 ?? ?? ?? ?? 80 8b e8 00 00 00 01",
        },
    ),
    (
        "mod_styles_live",
        Pattern {
            address: Address::At(33),
            code: "48 8b 9e 08 01 00 00 80 a3 e8 00 00 00 fe e8 ?? ?? ?? ?? 48 8b c8 e8 ?? ?? ?? ?? 48 8b d0 48 8b ce e8 ?? ?? ?? ??",
        },
    ),
    (
        "styles_ready",
        Pattern {
            address: Address::At(0),
            code: "e8 ?? ?? ?? ?? 84 c0 0f 84 ?? ?? ?? ?? 41 80 be b4 2d 00 00 00 41 0f 95 c7 49 8b 8e 20 01 00 00 e8 ?? ?? ?? ?? 48 85 c0 74 12 48 8d 15 ?? ?? ?? ?? 48 8b c8 e8 ?? ?? ?? ?? 4c 8b e0 45 0f b6 c7 49 8b d4 49 8d 8e c0 04 00 00 e8 ?? ?? ?? ?? 49 8d 8e c0 07 00 00 45 0f b6 8e 96 2d 00 00 41 c0 e9 04 41 80 e1 01 41 80 be b4 2d 00 00 00 41 0f 95 c0 41 8b 96 88 2d 00 00",
        },
    ),
    (
        "page_check",
        Pattern {
            address: Address::At(0),
            code: "e8 ?? ?? ?? ?? 48 8b 44 24 60 48 85 c0 74 6b 48 8d 48 18 48 8b 01 ff 50 20",
        },
    ),
    (
        "dependency_scan",
        Pattern {
            address: Address::At(0),
            code: "e8 ?? ?? ?? ?? 48 8d 54 24 30 48 8b cf e8 ?? ?? ?? ?? 48 8b 08 49 89 4d 00 48 c7 00 00 00 00 00",
        },
    ),
    (
        "dependency_scan",
        Pattern {
            address: Address::At(22),
            code: "48 8b 44 24 30 4c 8b 48 40 4c 8b c0 48 8d 95 30 02 00 00 48 8b cf e8 ?? ?? ?? ??",
        },
    ),
    (
        "dependency_scan",
        Pattern {
            address: Address::At(0),
            code: "e8 ?? ?? ?? ?? 48 8d 54 24 50 48 8b cf e8 ?? ?? ?? ?? 48 8b 08 48 8b 5c 24 38 48 89 0b",
        },
    ),
    (
        "dependency_scan",
        Pattern {
            address: Address::At(20),
            code: "4d 8b 4d 38 eb 04 4d 8b 4d 40 4d 8b c5 48 8d 55 00 48 8b cf e8 ?? ?? ?? ??",
        },
    ),
    (
        "restyle_view",
        Pattern {
            address: Address::At(9),
            code: "48 8b cb f3 0f 7f 44 24 30 e8 ?? ?? ?? ?? 48 8b 5c 24 50 48 83 c4 40 5f c3",
        },
    ),
    (
        "restyle_view",
        Pattern {
            address: Address::At(45),
            code: "e8 ?? ?? ?? ?? 48 8d 05 ?? ?? ?? ?? c7 44 24 20 03 00 00 00 0f 57 c0 48 89 44 24 28 4c 8d 44 24 20 48 8b d7 48 8b cb f3 0f 7f 44 24 30 e8 ?? ?? ?? ??",
        },
    ),
    (
        "unsubscribe_styles",
        Pattern {
            address: Address::At(0),
            code: "e8 ?? ?? ?? ?? 48 8b d7 48 8b cb e8 ?? ?? ?? ?? 48 8d 05 ?? ?? ?? ?? c7 44 24 20 03 00 00 00 0f 57 c0",
        },
    ),
    (
        "unsubscribe_styles",
        Pattern {
            address: Address::At(25),
            code: "48 89 5c 24 08 57 b8 40 00 00 00 e8 ?? ?? ?? ?? 48 2b e0 49 8b f8 48 8b d9 e8 ?? ?? ?? ??",
        },
    ),
    (
        "restore_state",
        Pattern {
            address: Address::At(0),
            code: "e8 ?? ?? ?? ?? 48 8b 8f 18 08 00 00 48 85 c9 74 13 41 8b c6 f0 0f c1 41 08",
        },
    ),
    (
        "restore_state",
        Pattern {
            address: Address::At(24),
            code: "48 8b 8f 10 08 00 00 48 85 c9 74 11 48 8b 97 18 08 00 00 48 85 d2 74 05 e8 ?? ?? ?? ??",
        },
    ),
    (
        "parser_ctor",
        Pattern {
            address: Address::At(52),
            code: "48 89 5c 24 08 48 89 6c 24 10 48 89 74 24 18 57 b8 70 01 00 00 e8 ?? ?? ?? ?? 48 2b e0 49 8b f9 49 8b f0 48 8b da 48 8b e9 41 b0 01 49 8b d1 48 8d 4c 24 40 e8 ?? ?? ?? ?? 90 48 8b d3 48 8d 4c 24 40 e8 ?? ?? ?? ?? 0f b6 84 24 a0 01 00 00 88 44 24 20 4c 8b cf 4c 8b c6 48 8d 54 24 40 48 8b cd e8 ?? ?? ?? ?? 90 48 8d 4c 24 40 e8 ?? ?? ?? ?? 48 8b c5 4c 8d 9c 24 70 01 00 00 49 8b 5b 10 49 8b 6b 18 49 8b 73 20 49 8b e3 5f c3",
        },
    ),
    (
        "parse_xaml_text",
        Pattern {
            address: Address::At(66),
            code: "48 89 5c 24 08 48 89 6c 24 10 48 89 74 24 18 57 b8 70 01 00 00 e8 ?? ?? ?? ?? 48 2b e0 49 8b f9 49 8b f0 48 8b da 48 8b e9 41 b0 01 49 8b d1 48 8d 4c 24 40 e8 ?? ?? ?? ?? 90 48 8b d3 48 8d 4c 24 40 e8 ?? ?? ?? ?? 0f b6 84 24 a0 01 00 00 88 44 24 20 4c 8b cf 4c 8b c6 48 8d 54 24 40 48 8b cd e8 ?? ?? ?? ?? 90 48 8d 4c 24 40 e8 ?? ?? ?? ?? 48 8b c5 4c 8d 9c 24 70 01 00 00 49 8b 5b 10 49 8b 6b 18 49 8b 73 20 49 8b e3 5f c3",
        },
    ),
    (
        "build_xaml_objects",
        Pattern {
            address: Address::At(97),
            code: "48 89 5c 24 08 48 89 6c 24 10 48 89 74 24 18 57 b8 70 01 00 00 e8 ?? ?? ?? ?? 48 2b e0 49 8b f9 49 8b f0 48 8b da 48 8b e9 41 b0 01 49 8b d1 48 8d 4c 24 40 e8 ?? ?? ?? ?? 90 48 8b d3 48 8d 4c 24 40 e8 ?? ?? ?? ?? 0f b6 84 24 a0 01 00 00 88 44 24 20 4c 8b cf 4c 8b c6 48 8d 54 24 40 48 8b cd e8 ?? ?? ?? ?? 90 48 8d 4c 24 40 e8 ?? ?? ?? ?? 48 8b c5 4c 8d 9c 24 70 01 00 00 49 8b 5b 10 49 8b 6b 18 49 8b 73 20 49 8b e3 5f c3",
        },
    ),
    (
        "parser_dtor",
        Pattern {
            address: Address::At(108),
            code: "48 89 5c 24 08 48 89 6c 24 10 48 89 74 24 18 57 b8 70 01 00 00 e8 ?? ?? ?? ?? 48 2b e0 49 8b f9 49 8b f0 48 8b da 48 8b e9 41 b0 01 49 8b d1 48 8d 4c 24 40 e8 ?? ?? ?? ?? 90 48 8b d3 48 8d 4c 24 40 e8 ?? ?? ?? ?? 0f b6 84 24 a0 01 00 00 88 44 24 20 4c 8b cf 4c 8b c6 48 8d 54 24 40 48 8b cd e8 ?? ?? ?? ?? 90 48 8d 4c 24 40 e8 ?? ?? ?? ?? 48 8b c5 4c 8d 9c 24 70 01 00 00 49 8b 5b 10 49 8b 6b 18 49 8b 73 20 49 8b e3 5f c3",
        },
    ),
    (
        "canvas_update",
        Pattern {
            address: Address::At(0),
            code: "e8 ?? ?? ?? ?? 48 8d 9e 60 30 00 00 48 89 5d c7 48 8b cb ff 15 ?? ?? ?? ?? 85 c0 75 0a",
        },
    ),
    (
        "canvas_update",
        Pattern {
            address: Address::At(24),
            code: "48 8b cf ff 15 ?? ?? ?? ?? 90 48 8d 8e c0 00 00 00 48 8d 96 80 31 00 00 e8 ?? ?? ?? ??",
        },
    ),
    (
        "uri_ctor",
        Pattern {
            address: Address::At(0),
            code: "e8 ?? ?? ?? ?? 48 8b f8 be 00 01 00 00 eb 1b 48 8d 15 ?? ?? ?? ?? 48 8d 8d 50 05 00 00",
        },
    ),
    (
        "uri_ctor",
        Pattern {
            address: Address::At(32),
            code: "0f 84 ?? ?? ?? ?? 83 f9 01 0f 85 ?? ?? ?? ?? 44 3b e9 75 1b 48 8d 15 ?? ?? ?? ?? 48 8d 4c 24 20 e8 ?? ?? ?? ??",
        },
    ),
    (
        "tooltips_init",
        Pattern {
            address: Address::At(0),
            code: "e8 ?? ?? ?? ?? 41 8b c7 86 86 c0 02 00 00 0f b6 86 c2 02 00 00 90 84 c0",
        },
    ),
    (
        "tooltips_init",
        Pattern {
            address: Address::At(21),
            code: "86 86 c1 02 00 00 0f b6 86 c0 02 00 00 90 84 c0 74 11 48 8b ce e8 ?? ?? ?? ??",
        },
    ),
    (
        "tooltips_reset",
        Pattern {
            address: Address::At(0),
            code: "e8 ?? ?? ?? ?? 41 8b c7 86 86 c1 02 00 00 0f b6 86 c0 02 00 00 90 84 c0",
        },
    ),
    (
        "tooltips_reset",
        Pattern {
            address: Address::At(21),
            code: "0f 28 f1 48 8b f1 45 33 ff 0f b6 81 c1 02 00 00 90 84 c0 74 0e e8 ?? ?? ?? ??",
        },
    ),
    (
        "unsubscribe",
        Pattern {
            address: Address::Code(134, 0),
            code: "48 8b 43 68 48 8b 48 50 48 83 c1 58 0f 57 c0 33 c0 0f 11 45 97 0f 11 45 a7 0f 11 45 b7 48 89 45 c7 48 89 5d af 48 8d 05 ?? ?? ?? ?? 48 89 45 b7 48 8d 05 ?? ?? ?? ?? 48 89 45 97 48 8d 05 ?? ?? ?? ?? 48 89 45 9f 48 8d 05 ?? ?? ?? ?? 48 89 45 a7 48 8d 45 97 48 89 45 8f 4c 8d 45 8f 48 8d 55 cf e8 ?? ?? ?? ?? 0f 57 c0 33 c0 0f 11 45 ff 0f 11 45 0f 0f 11 45 1f 48 89 45 2f 0f 10 45 cf 0f 29 45 17 48 8d 05 ?? ?? ?? ?? 48 89 45 ff 48 8d 05 ?? ?? ?? ?? 48 89 45 07 48 8d 05 ?? ?? ?? ?? 48 89 45 0f 48 8d 45 ff 48 89 45 f7 48 8d 4b 08 e8 ?? ?? ?? ?? 90 48 8b 4b 08 48 85 c9 74 0d 48 8b 41 10 45 33 c0 48 8d 53 10 ff d0 4c 89 7b 08",
        },
    ),
    (
        "set_styles",
        Pattern {
            address: Address::Code(1, 0),
            code: "e8 ?? ?? ?? ?? 48 8b d7 48 8b cb e8 ?? ?? ?? ?? 90 48 85 db 74 0b 48 8d 4b 10 48 8b 01 ff 50 20 90 80 7c 24 27 00",
        },
    ),
    (
        "set_styles",
        Pattern {
            address: Address::Code(24, 0),
            code: "e8 ?? ?? ?? ?? 48 8b d8 eb 02 33 db 48 89 9c 24 48 02 00 00 48 8b cb e8 ?? ?? ?? ??",
        },
    ),
    (
        "live_styles",
        Pattern {
            address: Address::Data(22, 0),
            code: "48 89 5c 24 18 57 b8 20 00 00 00 e8 ?? ?? ?? ?? 48 2b e0 48 8b 3d ?? ?? ?? ?? 48 8b d9 48 3b f9 74 7e 48 85 c9 74 1a 48 8b 41 10 48 83 c1 10 ff 50 18 48 8b cb e8 ?? ?? ?? ?? 48 8b 3d ?? ?? ?? ?? 48 8b 05 ?? ?? ?? ?? 4c 8d 44 24 30 48 8d 54 24 38 48 89 1d ?? ?? ?? ?? 48 8d 0d ?? ?? ?? ?? 48 89 5c 24 30 48 89 7c 24 38 ff 50 20 48 85 ff 74 0b 48 8b 47 10 48 8d 4f 10 ff 50 20",
        },
    ),
    (
        "xaml_provider",
        Pattern {
            address: Address::Data(3, 0),
            code: "48 8b 0d ?? ?? ?? ?? 48 85 c9 75 22 4c 8d 0d ?? ?? ?? ?? 45 33 c0 8d 51 5d 48 8d 0d ?? ?? ?? ??",
        },
    ),
    (
        "xaml_provider",
        Pattern {
            address: Address::Data(28, 0),
            code: "90 48 8b 4c 24 38 48 85 c9 0f 84 ?? ?? ?? ?? bf ff ff ff ff e9 ?? ?? ?? ?? 48 8b 0d ?? ?? ?? ??",
        },
    ),
    (
        "settings",
        Pattern {
            address: Address::Data(3, 0),
            code: "48 8b 05 ?? ?? ?? ?? 0f b6 48 34 85 c9 0f 84 ?? ?? ?? ?? 83 e9 01 0f 84 ?? ?? ?? ?? 83 e9 01 0f 84 ?? ?? ?? ??",
        },
    ),
    (
        "list entries",
        Pattern {
            address: Address::At(0),
            code: "4c 8b 41 08 4d 85 c0 74 25 48 63 41 14 48 8d 0c c0 49 8d 04 c8 49 8b c8 4c 3b c0 74 14 48 39 51 40 74 0e 48 83 c1 48 48 3b c8 75 f1 eb 03 49 8b c8 49 2b c8 48 b8 39 8e e3 38 8e e3 38 0e 48 f7 e9 48 8b fa 48 c1 ff 02 48 8b c7 48 c1 e8 3f 48 03 f8 48 63 c7 48 8d 0c c0 4c 8d 34 cd 00 00 00 00 4b 8d 34 06 48 8b 0e",
        },
    ),
    (
        "parser fields",
        Pattern {
            address: Address::At(7),
            code: "41 0f b6 f8 4c 8b c1 48 89 11 45 33 e4 4c 89 61 08 4c 89 61 10 44 89 61 18 8b 41 1c 25 17 00 00 ff 83 c8 17",
        },
    ),
    (
        "uri size",
        Pattern {
            address: Address::At(6),
            code: "44 89 21 8b 41 04 25 ff 01 00 ff 0d ff 01 00 00 89 41 04 66 c7 41 07 01 00 44 89 a1 08 02 00 00",
        },
    ),
    (
        "settings, colour-blind",
        Pattern {
            address: Address::Data(3, 0),
            code: "48 8b 05 ?? ?? ?? ?? 0f b6 88 80 07 00 00 83 e9 01 0f 84 ?? ?? ?? ?? 83 e9 01 0f 84 ?? ?? ?? ??",
        },
    ),
];
