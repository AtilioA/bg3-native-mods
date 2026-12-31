//! Written by `tools/patterns.py`, do not edit.

use crate::locate::{Address, Pattern};

/// What to find, by name. All patterns of a name that match must agree.
pub(crate) const PATTERNS: &[(&str, Pattern)] = &[
    (
        "worker_limit",
        Pattern {
            address: Address::At(0),
            code: "b8 06 00 00 00 3b d8 0f 4f d8 89 5f 20 0f 57 c0 0f 11 47 60",
        },
    ),
    (
        "worker_limit",
        Pattern {
            address: Address::At(17),
            code: "48 83 c0 fd 48 3b c3 48 0f 42 d8 83 fb 01 0f 4c dd b8 06 00 00 00",
        },
    ),
    (
        "client",
        Pattern {
            address: Address::Data(3, 0),
            code: "48 8b 05 ?? ?? ?? ?? 48 8b 88 90 00 00 00 8b 41 08 48 8b b6 b8 00 00 00",
        },
    ),
    (
        "letters",
        Pattern {
            address: Address::Code(1, 0),
            code: "e8 ?? ?? ?? ?? 48 8b cb 8b f0 e8 ?? ?? ?? ?? 3b f0 0f 85 ?? ?? ?? ?? 33 c9 4d 85 f6 74 09 49 63 04 24",
        },
    ),
    (
        "letters",
        Pattern {
            address: Address::Code(30, 0),
            code: "49 8b df bd 01 00 00 00 4c 3b f0 0f 83 ?? ?? ?? ?? 48 3b d9 0f 83 ?? ?? ?? ?? 48 8b cf e8 ?? ?? ?? ??",
        },
    ),
    (
        "lookup.call",
        Pattern {
            address: Address::At(0),
            code: "e8 ?? ?? ?? ?? 4c 8b c0 48 89 45 bf 48 85 c0 0f 84 ?? ?? ?? ?? 44 39 63 5c 75 13 33 c0",
        },
    ),
    (
        "lookup.call",
        Pattern {
            address: Address::At(25),
            code: "45 33 e4 48 8b 49 40 48 85 c9 0f 84 ?? ?? ?? ?? 45 33 c9 41 b0 01 48 8b d7 e8 ?? ?? ?? ??",
        },
    ),
    (
        "lookup.direct_call 0",
        Pattern {
            address: Address::At(0),
            code: "e8 ?? ?? ?? ?? 48 85 c0 75 06 48 83 c3 08 eb ba 48 8b 00 48 b9 ff ff ff ff ff ff 00 00",
        },
    ),
    (
        "lookup.direct_call 0",
        Pattern {
            address: Address::At(20),
            code: "48 8b 49 40 48 85 c9 74 15 45 33 c9 41 b0 01 48 8d 54 24 20 e8 ?? ?? ?? ??",
        },
    ),
    (
        "lookup.direct_call 1",
        Pattern {
            address: Address::At(0),
            code: "e8 ?? ?? ?? ?? 48 85 c0 75 06 48 83 c3 08 eb ba 8b 48 0c 85 c9 75 03 8b 48 08",
        },
    ),
    (
        "lookup.direct_call 1",
        Pattern {
            address: Address::At(20),
            code: "48 8b 49 40 48 85 c9 74 15 45 33 c9 41 b0 01 48 8d 54 24 40 e8 ?? ?? ?? ??",
        },
    ),
    (
        "lookup.walk_call",
        Pattern {
            address: Address::At(0),
            code: "e8 ?? ?? ?? ?? 0f b6 45 db 3c 01 75 58 80 7d d8 00 75 09 48 83 c3 08 48 3b f3",
        },
    ),
    (
        "lookup.walk_call",
        Pattern {
            address: Address::At(19),
            code: "c7 44 24 20 00 00 00 00 4c 8d 45 a7 48 8d 55 d7 48 8b 0b e8 ?? ?? ?? ??",
        },
    ),
    (
        "lookup.lock_call 0",
        Pattern {
            address: Address::At(3),
            code: "48 8b ce e8 ?? ?? ?? ?? 49 8b 5e 10 41 8b 46 1c 48 8d 3c c3 48 3b df 74 36",
        },
    ),
    (
        "lookup.lock_call 0",
        Pattern {
            address: Address::At(23),
            code: "48 8d b1 90 00 00 00 48 89 7c 24 40 4c 89 74 24 48 4c 8b f1 48 8b ce e8 ?? ?? ?? ??",
        },
    ),
    (
        "lookup.lock_call 1",
        Pattern {
            address: Address::At(0),
            code: "e8 ?? ?? ?? ?? 90 e8 ?? ?? ?? ?? 4c 89 65 df 48 8d 88 e8 00 00 00 4c 8d 4d df ba d0 00 00 00",
        },
    ),
    (
        "lookup.lock_call 1",
        Pattern {
            address: Address::At(27),
            code: "e8 ?? ?? ?? ?? 84 c0 0f 84 ?? ?? ?? ?? 49 8d be 90 00 00 00 48 89 7d f7 48 8b cf e8 ?? ?? ?? ??",
        },
    ),
    (
        "lookup.lock_call 2",
        Pattern {
            address: Address::At(0),
            code: "e8 ?? ?? ?? ?? 90 48 8b d3 49 8b cd e8 ?? ?? ?? ?? 4c 8b f0 48 89 45 d7 48 85 c0 0f 84 ?? ?? ?? ??",
        },
    ),
    (
        "lookup.lock_call 2",
        Pattern {
            address: Address::At(20),
            code: "4c 8b e9 45 33 ff 48 8d b9 90 00 00 00 48 89 7d df 48 8b cf e8 ?? ?? ?? ??",
        },
    ),
    (
        "lookup.find_node",
        Pattern {
            address: Address::Code(1, 0),
            code: "e8 ?? ?? ?? ?? 48 85 c0 74 19 48 83 78 18 00 74 12 48 8b 7c 24 38 b0 01",
        },
    ),
    (
        "lookup.find_node",
        Pattern {
            address: Address::Code(12, 0),
            code: "49 8b 0b 48 85 c9 74 26 48 8b d6 e8 ?? ?? ?? ?? 48 85 c0 74 19 48 83 78 18 00",
        },
    ),
    (
        "lookup index",
        Pattern {
            address: Address::At(0),
            code: "80 79 38 00 45 0f b6 f9 4c 8b f2 4c 8b d9 74 2c 4c 8d 51 08 45 84 c9 75 2d 49 83 3a 00 75 27 33 c0 48 8b 5c 24 30 48 8b 74 24 38 48 8b 7c 24 40 4c 8b 74 24 48 48 83 c4 20 41 5f c3 48 83 39 00",
        },
    ),
    (
        "lookup path",
        Pattern {
            address: Address::At(0),
            code: "8b 5a 08 4c 8b ca 85 db 0f 84 ?? ?? ?? ?? 48 8b 39 45 32 f6 0f 10 02 33 ed",
        },
    ),
    (
        "folders.file",
        Pattern {
            address: Address::At(0),
            code: "48 89 5c 24 08 48 89 74 24 10 48 89 7c 24 18 41 56 48 83 ec 30 4c 8b f1 48 8b 35 ?? ?? ?? ?? 48 8d be 90 00 00 00 48 8b cf e8 ?? ?? ?? ?? 48 8b 5e 10 8b 46 1c 48 8d 34 c3 48 3b f3 74 74 48 8b 0b 49 8b c6 41 83 7e 14 10 72 03 49 8b 06 48 89 44 24 20 41 8b 46 10 89 44 24 28 48 8b 49 40 48 85 c9 74 15 45 33 c9 41 b0 01 48 8d 54 24 20 e8 ?? ?? ?? ?? 48 85 c0 75 06 48 83 c3 08 eb ba 48 8b 00 48 b9 ff ff ff ff ff ff 00 00 48 23 c1 48 b9 ef be ad de ef be 00 00 48 3b c1 0f 95 c3 48 85 ff 74 09 48 8b cf ff 15 ?? ?? ?? ?? 0f b6 c3 eb 10 48 85 ff 74 09 48 8b cf ff 15 ?? ?? ?? ?? 32 c0 48 8b 5c 24 40 48 8b 74 24 48 48 8b 7c 24 50 48 83 c4 30 41 5e c3",
        },
    ),
    (
        "folders.folder",
        Pattern {
            address: Address::At(0),
            code: "48 89 5c 24 08 48 89 6c 24 10 48 89 74 24 18 57 48 83 ec 20 48 8b e9 48 8b 35 ?? ?? ?? ?? 48 8d be 90 00 00 00 48 8b cf e8 ?? ?? ?? ?? 48 8b 5e 10 8b 46 1c 48 8d 34 c3 48 3b f3 74 30 48 8b 03 48 8b 48 40 48 85 c9 74 0c 48 8b d5 e8 ?? ?? ?? ?? 84 c0 75 06 48 83 c3 08 eb dd 48 85 ff 74 09 48 8b cf ff 15 ?? ?? ?? ?? b0 01 eb 10 48 85 ff 74 09 48 8b cf ff 15 ?? ?? ?? ?? 32 c0 48 8b 5c 24 30 48 8b 6c 24 38 48 8b 74 24 40 48 83 c4 20 5f c3",
        },
    ),
    (
        "folders.list 0",
        Pattern {
            address: Address::At(0),
            code: "e8 ?? ?? ?? ?? 48 83 c3 08 48 3b df 75 d2 45 33 ff 48 85 f6 74 09 48 8b ce",
        },
    ),
    (
        "folders.list 0",
        Pattern {
            address: Address::At(20),
            code: "48 8d 44 24 58 48 89 44 24 20 45 0f b6 cf 4d 8b c5 49 8b d4 e8 ?? ?? ?? ??",
        },
    ),
    (
        "folders.list 1",
        Pattern {
            address: Address::At(0),
            code: "e8 ?? ?? ?? ?? 48 83 c3 08 48 3b df 75 d2 48 85 f6 74 09 48 8b ce ff 15 ?? ?? ?? ??",
        },
    ),
    (
        "folders.list 1",
        Pattern {
            address: Address::At(20),
            code: "48 8d 44 24 38 48 89 44 24 20 45 0f b6 cd 4d 8b c4 49 8b d7 e8 ?? ?? ?? ??",
        },
    ),
    (
        "folders.in_pak",
        Pattern {
            address: Address::At(0),
            code: "e8 ?? ?? ?? ?? 84 c0 75 5b 48 ff c7 48 3b 7d 88 48 8b 44 24 60 72 bb 48 85 db",
        },
    ),
    (
        "folders.in_pak",
        Pattern {
            address: Address::At(19),
            code: "49 8b 57 50 41 8b 47 60 48 89 55 c0 89 45 c8 48 8d 55 c0 e8 ?? ?? ?? ??",
        },
    ),
    (
        "tree_hash",
        Pattern {
            address: Address::At(0),
            code: "e8 ?? ?? ?? ?? 48 89 84 24 c0 00 00 00 4c 8b c0 48 8d 05 ?? ?? ?? ?? 48 89 84 24 b8 00 00 00",
        },
    ),
    (
        "tree_hash",
        Pattern {
            address: Address::At(21),
            code: "0f 28 44 24 40 8b dd 41 b6 01 48 8d 4c 24 60 66 0f 7f 44 24 60 e8 ?? ?? ?? ??",
        },
    ),
    (
        "module.check",
        Pattern {
            address: Address::At(0),
            code: "41 8b 45 18 49 63 54 24 20 85 c0 0f 84 ?? ?? ?? ?? 83 fa 03 0f 85 ?? ?? ?? ?? f3 0f 10 ac 95 54 04 00 00",
        },
    ),
    (
        "module.tags",
        Pattern {
            address: Address::Data(3, 0),
            code: "48 8d 05 ?? ?? ?? ?? 49 89 06 49 8d be a8 00 00 00 48 89 7d b0 48 89 37",
        },
    ),
    (
        "module.tags",
        Pattern {
            address: Address::Data(25, 0),
            code: "89 5d a0 4c 8d 4d d8 4c 8b c7 49 8b d5 49 8b ce e8 ?? ?? ?? ?? 90 48 8d 05 ?? ?? ?? ??",
        },
    ),
    (
        "module.slow 0",
        Pattern {
            address: Address::Data(48, 0),
            code: "44 8d 43 05 48 8d 15 ?? ?? ?? ?? 48 8d 4d e0 e8 ?? ?? ?? ?? 90 8b f3 89 5d b0 4c 8d 4d e0 4d 8b c4 49 8b d7 48 8b cf e8 ?? ?? ?? ?? 90 48 8d 05 ?? ?? ?? ?? 48 89 07 48 8d 8f a8 00 00 00 48 89 4d d8 8d 53 24 e8 ?? ?? ?? ?? 90 8b 05 ?? ?? ?? ?? 89 45 b8 48 8d 55 b8 49 8b ce e8 ?? ?? ?? ?? 48 89 38 40 f6 c6 01 0f 84 ?? ?? ?? ?? 83 7d f4 10 0f 82 ?? ?? ?? ?? 48 8b 7d e0 e8 ?? ?? ?? ?? 4c 8b f0 48 85 ff 0f 84 ?? ?? ?? ?? c7 45 b0 ff ff ff ff 48 63 90 c8 00 00 00 85 d2 74 15 48 8b 48 48 48 3b f9 72 0c 48 03 88 d0 00 00 00 48 3b f9 72 78 48 83 fa 01 7e 20 0f 1f 00 49 8b 44 de 48 48 3b f8 72 0b 48 05 00 00 00 10 48 3b f8 72 5a 48 ff c3 48 3b da 7c e3 0f b6 05 ?? ?? ?? ?? 84 c0 0f 84 ?? ?? ?? ?? 49 8b 9e 30 0b 00 00 48 8b cb ff 15 ?? ?? ?? ?? 85 c0 75 09 48 8b cb ff 15 ?? ?? ?? ?? 4d 8b 86 38 0b 00 00 49 63 40 08 85 c0 75 3e 48 8b cb ff 15 ?? ?? ?? ?? 48 8b cf ff 15 ?? ?? ?? ?? e9 ?? ?? ?? ?? 4c 8d 45 b0 48 8b d7 e8 ?? ?? ?? ?? 84 c0 74 9e 49 8d 8e e8 00 00 00 4c 8b c7 8b 55 b0 e8 ?? ?? ?? ?? e9 ?? ?? ?? ?? 48 8b c8 33 d2 48 8b c7 48 f7 f1 48 63 ca 49 8b 00 8b 34 88 85 f6 78 17 49 8b 50 20 8b ce 48 39 3c ca 74 10 49 8b 40 10 8b 34 88 85 f6 79 ed be ff ff ff ff 48 8b cb ff 15 ?? ?? ?? ?? 83 fe ff 75 0e 48 8b cf ff 15 ?? ?? ?? ?? e9 ?? ?? ?? ?? 0f b6 05 ?? ?? ?? ?? 84 c0 74 75 49 8b 9e 30 0b 00 00 48 8b cb ff 15 ?? ?? ?? ?? 85 c0 75 09 48 8b cb ff 15 ?? ?? ?? ?? 4d 8b 86 38 0b 00 00 49 63 40 08 85 c0 74 40 48 8b c8 33 d2 48 8b c7 48 f7 f1 48 63 ca 49 8b 00 8b 14 88 85 d2 78 28 4d 8b 48 20 0f 1f 80 00 00 00 00 8b ca 49 39 3c c9 74 0d 49 8b 40 10 8b 14 88 85 d2 79 ed eb 08 49 8b c8 e8 ?? ?? ?? ?? 48 8b cb ff 15 ?? ?? ?? ?? e8 ?? ?? ?? ?? 48 8b d8 48 8b c8 ff 15 ?? ?? ?? ?? 85 c0 75 09 48 8b cb ff 15 ?? ?? ?? ?? 48 8b cf e8 ?? ?? ?? ?? 48 8b cb ff 15 ?? ?? ?? ?? c7 45 f0 00 00 00 00 c7 45 f4 0f 00 00 00 c6 45 e0 00 41 8b 07 83 f8 ff 74 1b 89 45 b8 48 8b 0d ?? ?? ?? ?? 48 81 c1 00 c6 00 00 48 8d 55 b8 e8 ?? ?? ?? ?? 90 41 8b 04 24 83 f8 ff 74 1b 89 45 b8 48 8b 0d ?? ?? ?? ?? 48 81 c1 00 c6 00 00 48 8d 55 b8 e8 ?? ?? ?? ?? 90 48 8b 4d f8 48 33 cc e8 ?? ?? ?? ?? 48 83 c4 70 41 5f 41 5e 41 5c 5f 5e 5b 5d c3",
        },
    ),
    (
        "module.slow 0",
        Pattern {
            address: Address::Data(48, 0),
            code: "44 8d 43 05 48 8d 15 ?? ?? ?? ?? 48 8d 4d e0 e8 ?? ?? ?? ?? 90 8b f3 89 5d b0 4c 8d 4d e0 4d 8b c4 49 8b d7 48 8b cf e8 ?? ?? ?? ?? 90 48 8d 05 ?? ?? ?? ??",
        },
    ),
    (
        "module.slow 1",
        Pattern {
            address: Address::Data(3, 0),
            code: "48 8d 05 ?? ?? ?? ?? 48 89 03 48 8d 83 a8 00 00 00 48 89 45 10 33 d2 48 89 10",
        },
    ),
    (
        "module.slow 1",
        Pattern {
            address: Address::Data(25, 0),
            code: "48 89 5c 24 10 55 48 8b ec 48 83 ec 20 48 8b d9 e8 ?? ?? ?? ?? 90 48 8d 05 ?? ?? ?? ??",
        },
    ),
    (
        "module.localization",
        Pattern {
            address: Address::At(7),
            code: "48 8b d9 0f b6 49 20 e8 ?? ?? ?? ?? 48 8b 43 18 f0 ff 48 18 48 83 c4 20 5b c3",
        },
    ),
    (
        "module.localization",
        Pattern {
            address: Address::At(13),
            code: "40 53 48 83 ec 20 48 8b d9 0f b6 49 20 e8 ?? ?? ?? ?? 48 8b 43 18 f0 ff 48 18",
        },
    ),
    (
        "module.sound",
        Pattern {
            address: Address::At(0),
            code: "e8 ?? ?? ?? ?? 48 8b cb e8 ?? ?? ?? ?? 48 8b 15 ?? ?? ?? ?? 33 f6 f3 0f 10 35 ?? ?? ?? ?? 44 8b 82 60 06 00 00",
        },
    ),
    (
        "module.sound",
        Pattern {
            address: Address::At(25),
            code: "48 8b 98 88 00 00 00 48 8b 41 18 48 8b d3 48 8b 48 10 48 8b 89 40 01 00 00 e8 ?? ?? ?? ??",
        },
    ),
    (
        "module.sound_end",
        Pattern {
            address: Address::At(0),
            code: "e8 ?? ?? ?? ?? 48 8b 47 18 48 8b 5c 24 60 48 8b 74 24 68 0f 28 74 24 40",
        },
    ),
    (
        "module.sound_end",
        Pattern {
            address: Address::At(19),
            code: "48 89 74 24 30 48 8b cb 48 89 44 24 28 f3 0f 11 74 24 20 e8 ?? ?? ?? ??",
        },
    ),
    (
        "module.last_bank",
        Pattern {
            address: Address::At(15),
            code: "48 83 c1 28 48 8b 50 10 48 8b 92 40 01 00 00 e8 ?? ?? ?? ?? 48 8b 43 18 f0 ff 48 18 48 83 c4 20 5b c3",
        },
    ),
    (
        "module.last_bank",
        Pattern {
            address: Address::At(25),
            code: "48 8b d9 48 8b 0d ?? ?? ?? ?? 48 83 c1 28 48 8b 50 10 48 8b 92 40 01 00 00 e8 ?? ?? ?? ??",
        },
    ),
    (
        "module.content",
        Pattern {
            address: Address::At(7),
            code: "48 8b 89 40 01 00 00 e8 ?? ?? ?? ?? 48 8b 43 18 f0 ff 48 18 48 83 c4 20 5b c3",
        },
    ),
    (
        "module.content",
        Pattern {
            address: Address::At(22),
            code: "48 83 ec 20 48 8b 41 18 48 8b d9 48 8b 48 10 48 8b 89 40 01 00 00 e8 ?? ?? ?? ??",
        },
    ),
    (
        "module.formulas",
        Pattern {
            address: Address::At(0),
            code: "e8 ?? ?? ?? ?? 48 8b cf e8 ?? ?? ?? ?? 48 8b 8d d8 00 00 00 48 33 cc e8 ?? ?? ?? ?? 48 8b 9c 24 30 02 00 00",
        },
    ),
    (
        "module.formulas",
        Pattern {
            address: Address::At(31),
            code: "48 8b cb ff 15 ?? ?? ?? ?? 48 8b cf e8 ?? ?? ?? ?? 48 8b cb ff 15 ?? ?? ?? ?? eb 10 48 8b cf e8 ?? ?? ?? ??",
        },
    ),
    (
        "module.stats_end",
        Pattern {
            address: Address::At(0),
            code: "e8 ?? ?? ?? ?? 41 c6 86 00 04 00 00 00 b8 01 00 00 00 41 86 86 02 04 00 00",
        },
    ),
    (
        "module.stats_end",
        Pattern {
            address: Address::At(30),
            code: "49 8b 8e a8 03 00 00 e8 ?? ?? ?? ?? 49 8d 8e e0 01 00 00 49 8b d4 e8 ?? ?? ?? ?? 49 8b ce e8 ?? ?? ?? ??",
        },
    ),
    (
        "module.voices",
        Pattern {
            address: Address::At(31),
            code: "4c 8b f1 48 8b 01 48 8b 50 10 48 8b 92 40 01 00 00 48 81 c2 58 01 00 00 48 8b 0d ?? ?? ?? ?? e8 ?? ?? ?? ??",
        },
    ),
    (
        "module.voices_pointer",
        Pattern {
            address: Address::Data(27, 0),
            code: "4c 8b f1 48 8b 01 48 8b 50 10 48 8b 92 40 01 00 00 48 81 c2 58 01 00 00 48 8b 0d ?? ?? ?? ?? e8 ?? ?? ?? ??",
        },
    ),
    (
        "module.atlases",
        Pattern {
            address: Address::At(18),
            code: "48 8b 0d ?? ?? ?? ?? 48 8b 50 10 48 8b 92 40 01 00 00 e8 ?? ?? ?? ?? 48 8b 43 18 f0 ff 48 18 48 83 c4 20 5b c3",
        },
    ),
    (
        "module.atlases",
        Pattern {
            address: Address::At(27),
            code: "e8 ?? ?? ?? ?? 48 8b 43 18 48 8b 0d ?? ?? ?? ?? 48 8b 50 10 48 8b 92 40 01 00 00 e8 ?? ?? ?? ??",
        },
    ),
    (
        "module.atlases_pointer",
        Pattern {
            address: Address::Data(7, 0),
            code: "48 8b 43 18 48 8b 0d ?? ?? ?? ?? 48 8b 50 10 48 8b 92 40 01 00 00 e8 ?? ?? ?? ?? 48 8b 43 18",
        },
    ),
    (
        "module.bank_job",
        Pattern {
            address: Address::Code(138, 0),
            code: "49 8b 45 30 48 8b 58 30 48 85 db 74 0a 48 63 40 2c 4c 8d 24 c3 eb 03 4c 8b e7 49 3b dc 0f 84 ?? ?? ?? ?? 90 4c 8b 33 f0 41 ff 45 18 e8 ?? ?? ?? ?? 48 c7 44 24 20 10 00 00 00 ba 50 00 00 00 48 8b c8 e8 ?? ?? ?? ?? 48 8b f0 48 89 44 24 30 48 85 c0 0f 84 ?? ?? ?? ?? 0f 57 c0 33 c0 0f 11 85 b8 00 00 00 0f 11 85 c8 00 00 00 0f 11 85 d8 00 00 00 48 89 85 e8 00 00 00 4c 89 b5 d0 00 00 00 4c 89 ad d8 00 00 00 48 8d 05 ?? ?? ?? ??",
        },
    ),
    (
        "module.bank_job body",
        Pattern {
            address: Address::At(0),
            code: "40 53 48 83 ec 20 48 8b d9 48 8b 49 18 48 8b 43 20 4c 8b 01 48 8b 50 10 48 8b 92 40 01 00 00 48 81 c2 58 01 00 00 41 ff 50 08 48 8b 43 20 f0 ff 48 18 48 83 c4 20 5b c3",
        },
    ),
    (
        "module.templates_job",
        Pattern {
            address: Address::Code(3, 0),
            code: "48 8d 05 ?? ?? ?? ?? 48 89 85 f8 01 00 00 48 8d 05 ?? ?? ?? ?? 48 89 85 00 02 00 00 48 8d 05 ?? ?? ?? ?? 48 89 85 08 02 00 00 48 8d 85 f8 01 00 00 48 89 85 f0 01 00 00 41 83 cf 08",
        },
    ),
    (
        "module.templates_job",
        Pattern {
            address: Address::Code(48, 0),
            code: "e9 ?? ?? ?? ?? 0f 57 c0 33 c0 0f 11 85 f8 01 00 00 0f 11 85 08 02 00 00 0f 11 85 18 02 00 00 48 89 85 28 02 00 00 4c 89 ad 10 02 00 00 48 8d 05 ?? ?? ?? ??",
        },
    ),
    (
        "module.stats_job",
        Pattern {
            address: Address::Code(3, 0),
            code: "48 8d 05 ?? ?? ?? ?? 48 89 85 38 02 00 00 48 8d 05 ?? ?? ?? ?? 48 89 85 40 02 00 00 48 8d 05 ?? ?? ?? ?? 48 89 85 48 02 00 00 48 8d 85 38 02 00 00 48 89 85 30 02 00 00 41 83 cf 10",
        },
    ),
    (
        "module.stats_job",
        Pattern {
            address: Address::Code(48, 0),
            code: "e9 ?? ?? ?? ?? 0f 57 c0 33 c0 0f 11 85 38 02 00 00 0f 11 85 48 02 00 00 0f 11 85 58 02 00 00 48 89 85 68 02 00 00 4c 89 ad 50 02 00 00 48 8d 05 ?? ?? ?? ??",
        },
    ),
    (
        "nodes.search",
        Pattern {
            address: Address::At(20),
            code: "3b 9f 84 00 00 00 0f 8d ?? ?? ?? ?? 85 db 0f 88 ?? ?? ?? ?? 4c 8b 77 78 66 90 4c 63 db 49 c1 e3 04 4d 03 de 41 8b 13 83 fa ff 74 19 41 39 73 04 75 13 48 8d 8f 98 00 00 00 e8 ?? ?? ?? ?? 41 8b 0f 39 08 74 11 41 8b 43 08 8b eb 8b d8 85 c0 79 c9",
        },
    ),
    (
        "nodes.not_found",
        Pattern {
            address: Address::Code(17, 0),
            code: "41 ba ff ff ff ff 41 8b ea 3b 9f 84 00 00 00 0f 8d ?? ?? ?? ?? 85 db 0f 88 ?? ?? ?? ?? 4c 8b 77 78",
        },
    ),
    (
        "nvidia",
        Pattern {
            address: Address::At(0),
            code: "e8 ?? ?? ?? ?? 48 8b 46 18 48 8b 08 83 b9 80 01 00 00 03 0f 94 c0 88 81 90 01 00 00",
        },
    ),
    (
        "nvidia",
        Pattern {
            address: Address::At(19),
            code: "eb 0a c7 83 80 01 00 00 02 00 00 00 48 8b 4e 18 48 8b 09 e8 ?? ?? ?? ??",
        },
    ),
    (
        "nvidia",
        Pattern {
            address: Address::At(0),
            code: "e8 ?? ?? ?? ?? 0f 57 c9 33 c0 0f 11 8d f0 04 00 00 0f 11 8d 00 05 00 00",
        },
    ),
    (
        "nvidia",
        Pattern {
            address: Address::At(27),
            code: "48 8b 0a e8 ?? ?? ?? ?? 49 8b 4d 18 48 8b 09 e8 ?? ?? ?? ?? 49 8b 4d 18 48 8b 09 e8 ?? ?? ?? ??",
        },
    ),
    (
        "collect_scripts",
        Pattern {
            address: Address::At(0),
            code: "48 89 74 24 10 57 48 83 ec 20 44 0f b6 ca 41 8b f8 48 8b f1",
        },
    ),
    (
        "script_step",
        Pattern {
            address: Address::At(0),
            code: "48 89 6c 24 10 48 89 74 24 18 57 48 83 ec 20 48 8b 71 18 48 8b e9",
        },
    ),
    (
        "template_search",
        Pattern {
            address: Address::At(4),
            code: "4c 8d 4a 10 33 c9 41 8b 51 0c 85 d2 74 14 4d 8b 01 0f 1f 44 00 00 49 39 34 c8 74 0b ff c1 3b ca 72 f4 b9 ff ff ff ff 48 63 d1 49 8b c9 e8 ?? ?? ?? ??",
        },
    ),
    (
        "tile_sleep",
        Pattern {
            address: Address::At(0),
            code: "e8 ?? ?? ?? ?? 8b 4c 24 30 42 8d 04 31 3b 44 24 60 0f 82 ?? ?? ?? ?? 45 85 ff 74 17",
        },
    ),
    (
        "tile_sleep",
        Pattern {
            address: Address::At(30),
            code: "89 44 24 48 e8 ?? ?? ?? ?? 48 2b 45 b8 48 3d d0 07 00 00 0f 8f ?? ?? ?? ?? b9 01 00 00 00 e8 ?? ?? ?? ??",
        },
    ),
    (
        "passives",
        Pattern {
            address: Address::At(0),
            code: "b9 28 01 00 00 e8 ?? ?? ?? ?? 48 8b c8 48 89 43 08 48 85 c0 74 08 48 05 28 01 00 00 eb 03 49 8b c7 48 2b c1 48 c1 f8 03 4c 63 c0 49 c1 e0 03 33 d2 e8 ?? ?? ?? ?? 45 8b d7 44 39 7b 04 76 58 0f 1f 84 00 00 00 00 00 41 8b c2 4c 8b 0c c5 00 00 00 00 4d 85 c9 74 37 41 8b 49 08 b8 4d 91 cf ba f7 e1 8b c1 2b c2 d1 e8 03 c2 c1 e8 05 6b c0 25 2b c8 4d 8b c1 4d 8b 09 8b d1 48 8b 4b 08 48 8b 04 d1 49 89 00 4c 89 04 d1 4d 85 c9 75 c9 41 ff c2 44 3b 53 04 72 b0 c7 43 04 25 00 00 00 e8 ?? ?? ?? ??",
        },
    ),
    (
        "honour.load",
        Pattern {
            address: Address::At(0),
            code: "e8 ?? ?? ?? ?? eb 03 49 8b c5 48 8b d0 48 8b cf e8 ?? ?? ?? ?? 48 8b 9e 90 00 00 00",
        },
    ),
    (
        "honour.load",
        Pattern {
            address: Address::At(25),
            code: "48 81 c2 c0 01 00 00 48 8d 4d a8 e8 ?? ?? ?? ?? 45 33 c0 48 8b d0 48 8b cb e8 ?? ?? ?? ??",
        },
    ),
    (
        "honour mods",
        Pattern {
            address: Address::At(20),
            code: "8b 05 ?? ?? ?? ?? 48 69 d0 f8 00 00 00 48 03 51 30 48 8b 3a 4c 8b b6 40 01 00 00",
        },
    ),
    (
        "honour.rules",
        Pattern {
            address: Address::At(0),
            code: "48 89 5c 24 08 55 56 57 41 54 41 55 41 56 41 57 48 8d 6c 24 d9 48 81 ec f0 00 00 00 48 8b 05 ?? ?? ?? ?? 48 33 c4 48 89 45 17 4d 8b e8 4c 8b f2 48 8b 35 ?? ?? ?? ?? 4c 8b 3d ?? ?? ?? ?? 48 8b ce e8 ?? ?? ?? ?? 48 8b f8 48 8b ce e8 ?? ?? ?? ?? 48 8b d8 48 8b ce e8 ?? ?? ?? ?? 4c 8b c8 48 8b ce e8 ?? ?? ?? ?? 48 89 7c 24 28 48 89 5c 24 20 4c 8b c0 49 8b d6 48 8d 4c 24 38 e8 ?? ?? ?? ?? 90 45 33 e4 48 8b 5c 24 38 48 85 db 74 0f 48 63 44 24 44 48 8d 0c 40 4c 8d 34 cb eb 03 4d 8b f4 49 3b de 0f 84 ?? ?? ?? ?? 66 0f 1f 44 00 00 48 8b cb 83 7b 14 10 72 03 48 8b 0b 8b 43 10 48 89 4c 24 48 89 45 87 48 8d 54 24 48 49 8d 8f d0 00 00 00 e8 ?? ?? ?? ?? 48 8b f0 48 8b 15 ?? ?? ?? ?? 48 8b c8 e8 ?? ?? ?? ?? 84 c0 0f 85 ?? ?? ?? ?? 41 8b cc 45 8b 45 14 45 85 c0 74 30 4d 8b 4d 08 44 8b 56 08 66 66 0f 1f 84 00 00 00 00 00 8b c1 48 6b d0 78 46 39 14 0a 74 09 ff c1 41 3b c8 72 ed eb 09 83 f9 ff 0f 85 ?? ?? ?? ?? 48 8d 55 97 48 8b ce e8 ?? ?? ?? ?? 90 48 8b d0 49 8d 4d 08 e8 ?? ?? ?? ??",
        },
    ),
    (
        "stats.call 0",
        Pattern {
            address: Address::At(0),
            code: "e8 ?? ?? ?? ?? 48 8d 8f 04 10 00 00 33 d2 41 b8 00 f0 01 00 e8 ?? ?? ?? ?? 33 d2 48 8d 8f 04 00 02 00",
        },
    ),
    (
        "stats.call 0",
        Pattern {
            address: Address::At(21),
            code: "49 8b e8 48 8b da 48 8b f9 33 d2 48 83 c1 04 41 b8 00 10 00 00 e8 ?? ?? ?? ??",
        },
    ),
    (
        "stats.call 1",
        Pattern {
            address: Address::At(0),
            code: "e8 ?? ?? ?? ?? 33 d2 48 8d 8f 04 00 02 00 41 b8 00 10 00 00 e8 ?? ?? ?? ?? 33 d2 48 8d 8f 04 10 02 00",
        },
    ),
    (
        "stats.call 1",
        Pattern {
            address: Address::At(26),
            code: "41 b8 00 10 00 00 e8 ?? ?? ?? ?? 48 8d 8f 04 10 00 00 33 d2 41 b8 00 f0 01 00 e8 ?? ?? ?? ??",
        },
    ),
    (
        "stats.call 2",
        Pattern {
            address: Address::At(0),
            code: "e8 ?? ?? ?? ?? 33 d2 48 8d 8f 04 10 02 00 41 b8 00 01 00 00 e8 ?? ?? ?? ?? 48 8b 8c 24 90 10 00 00",
        },
    ),
    (
        "stats.call 2",
        Pattern {
            address: Address::At(26),
            code: "41 b8 00 f0 01 00 e8 ?? ?? ?? ?? 33 d2 48 8d 8f 04 00 02 00 41 b8 00 10 00 00 e8 ?? ?? ?? ??",
        },
    ),
    (
        "stats.search",
        Pattern {
            address: Address::At(12),
            code: "41 8b 8c 24 4c 03 00 00 85 c9 74 1b 49 8b 94 24 40 03 00 00 8b c7 39 1c 82 74 08 ff c7 3b f9 73 06 eb f1",
        },
    ),
    (
        "stats.text_search",
        Pattern {
            address: Address::At(16),
            code: "4d 63 7e 0c 49 c1 e7 04 4c 03 fb 49 3b df 74 25 48 8b f3 0f 1f 00 48 8b de 48 8d 55 cf 48 8b ce e8 ?? ?? ?? ?? 84 c0 75 0c 48 8d 5e 10 48 8b f3 49 3b df 75 e1",
        },
    ),
    (
        "stats.plain_search",
        Pattern {
            address: Address::At(0),
            code: "e8 ?? ?? ?? ?? 4c 8b 07 4d 85 c0 74 0e 48 63 47 0c 48 8d 14 40 49 8d 04 d0",
        },
    ),
    (
        "stats.plain_search",
        Pattern {
            address: Address::At(24),
            code: "48 8d b9 08 04 00 00 48 8b f2 48 8b d9 4c 8b c2 48 8b d7 48 8d 4c 24 30 e8 ?? ?? ?? ??",
        },
    ),
    (
        "stats text",
        Pattern {
            address: Address::At(4),
            code: "48 83 ec 30 48 8b 1a 4d 8b f0 48 8b f1 48 85 db 0f 84 ?? ?? ?? ?? 48 63 42 0c",
        },
    ),
    (
        "stats.table",
        Pattern {
            address: Address::At(0),
            code: "ba 0d 00 00 00 e8 ?? ?? ?? ?? 90 4c 89 b6 d8 03 00 00 48 c7 86 e0 03 00 00 dc 05 00 00",
        },
    ),
    (
        "stats.table",
        Pattern {
            address: Address::At(17),
            code: "c7 86 b8 03 00 00 ff ff ff ff 48 8d 8e c0 03 00 00 ba 0d 00 00 00",
        },
    ),
    (
        "story",
        Pattern {
            address: Address::At(0),
            code: "e8 ?? ?? ?? ?? 0f b6 f0 83 bd 74 01 00 00 08 72 17 48 8b 9d 60 01 00 00",
        },
    ),
    (
        "story",
        Pattern {
            address: Address::At(23),
            code: "e8 ?? ?? ?? ?? 90 4c 8d 85 48 01 00 00 48 8d 95 60 01 00 00 48 8b cb e8 ?? ?? ?? ??",
        },
    ),
    (
        "story osiris",
        Pattern {
            address: Address::At(11),
            code: "4c 8b f9 45 33 ed 44 89 6c 24 38 48 8b 49 10 48 85 c9 75 07 32 c0 e9 ?? ?? ?? ?? ff 15 ?? ?? ?? ?? 83 7b 14 08 72 03 48 8b 1b",
        },
    ),
    (
        "streaming.menu",
        Pattern {
            address: Address::At(0),
            code: "e8 ?? ?? ?? ?? 83 38 01 75 38 c6 43 3c 00 c7 43 20 05 00 00 00 48 83 c4 20",
        },
    ),
    (
        "streaming.menu",
        Pattern {
            address: Address::At(20),
            code: "48 8d 4b 2c c6 44 24 31 00 48 8d 54 24 30 44 0f b7 4c 24 30 e8 ?? ?? ?? ??",
        },
    ),
    (
        "streaming.prepare_running",
        Pattern {
            address: Address::At(0),
            code: "e8 ?? ?? ?? ?? 40 84 ff 75 07 83 7c 24 60 01 74 0b 83 7c 24 64 01 0f 85 ?? ?? ?? ??",
        },
    ),
    (
        "streaming.prepare_running",
        Pattern {
            address: Address::At(19),
            code: "49 8d 4e 20 88 5c 24 51 48 8d 54 24 60 44 0f b7 4c 24 50 e8 ?? ?? ?? ??",
        },
    ),
    (
        "streaming.fast_travel 0",
        Pattern {
            address: Address::At(23),
            code: "66 c7 44 24 3a 05 01 44 0f b7 4c 24 3a 0f 28 d7 48 8d 95 50 01 00 00 e8 ?? ?? ?? ?? 83 38 01",
        },
    ),
    (
        "streaming.fast_travel 1",
        Pattern {
            address: Address::At(23),
            code: "66 c7 44 24 3c 05 01 44 0f b7 4c 24 3c 0f 28 d7 48 8d 95 c8 01 00 00 e8 ?? ?? ?? ?? 44 39 28",
        },
    ),
    (
        "streaming.timer_start 0",
        Pattern {
            address: Address::At(32),
            code: "48 8b cb e8 ?? ?? ?? ?? 48 8b f8 48 85 c0 74 6b 41 b8 04 00 00 00 48 8b 15 ?? ?? ?? ?? 48 8b cb e8 ?? ?? ?? ?? 8b 10 48 8d 05 ?? ?? ?? ?? 48 89 44 24 20 c7 44 24 28 00 00 00 00 48 8d 05 ?? ?? ?? ?? 48 89 44 24 30 48 89 5c 24 38 0f 10 44 24 20 0f 11 44 24 40 48 8b 07 4c 8d 44 24 30 48 8b cf ff 90 48 01 00 00 89 83 40 01 00 00 33 d2 48 8d 4c 24 30 48 8b 44 24 30 ff 10 48 8b 4c 24 50 48 33 cc e8 ?? ?? ?? ?? 48 8b 5c 24 78 48 83 c4 60 5f c3",
        },
    ),
    (
        "streaming.timer_start 0",
        Pattern {
            address: Address::At(32),
            code: "48 8b cb e8 ?? ?? ?? ?? 48 8b f8 48 85 c0 74 6b 41 b8 04 00 00 00 48 8b 15 ?? ?? ?? ?? 48 8b cb e8 ?? ?? ?? ??",
        },
    ),
    (
        "streaming.timer_start 1",
        Pattern {
            address: Address::At(32),
            code: "48 8b d9 e8 ?? ?? ?? ?? 48 8b f8 48 85 c0 74 6b 41 b8 04 00 00 00 48 8b 15 ?? ?? ?? ?? 48 8b cb e8 ?? ?? ?? ?? 8b 10 48 8d 05 ?? ?? ?? ?? 48 89 44 24 20 c7 44 24 28 00 00 00 00 48 8d 05 ?? ?? ?? ?? 48 89 44 24 30 48 89 5c 24 38 0f 10 44 24 20 0f 11 44 24 40 48 8b 07 4c 8d 44 24 30 48 8b cf ff 90 48 01 00 00 89 83 40 01 00 00 33 d2 48 8d 4c 24 30 48 8b 44 24 30 ff 10 48 8b 4c 24 50 48 33 cc e8 ?? ?? ?? ?? 48 8b 5c 24 78 48 83 c4 60 5f c3",
        },
    ),
    (
        "streaming.timer_start 1",
        Pattern {
            address: Address::At(32),
            code: "48 8b d9 e8 ?? ?? ?? ?? 48 8b f8 48 85 c0 74 6b 41 b8 04 00 00 00 48 8b 15 ?? ?? ?? ?? 48 8b cb e8 ?? ?? ?? ??",
        },
    ),
    (
        "strings.start",
        Pattern {
            address: Address::At(31),
            code: "b8 01 80 00 80 41 f7 e4 c1 ea 0f 69 c2 ff ff 00 00 41 8b cc 2b c8 48 63 c1 48 05 18 02 00 00 49 8d 3c c7 48 89 7c 24 20 49 8b 87 80 10 00 00 48 89 45 e7 44 89 65 ef 41 0f 10 45 00 0f 11 45 f7 88 5d 0f 48 89 5d 17 c7 45 1b 01 00 00 00 4c 89 7d df 49 c7 c6 ff ff ff ff e8 ?? ?? ?? ?? 48 63 c8 48 c1 e1 06 49 8b 87 00 10 00 00 90 90 4a 89 04 39 48 8b 1f 90 48 8b f7 48 89 7c 24 28 48 8b c3 48 c1 e8 20 a8 01 0f 85 ?? ?? ?? ?? 8b fb 66 90 8b c7 83 e0 0f 48 8d 3c c0 48 c1 e7 09 49 03 bf 80 10 00 00 e8 ?? ?? ?? ?? 48 63 c8 48 c1 e1 06 48 8b 87 00 10 00 00 90 90 48 89 04 39 48 8b 8f 40 11 00 00 90 48 8b c3 48 c1 e8 04 0f b7 c0 8b f3 48 c1 ee 14 48 0f af b7 88 10 00 00 48 03 34 c1 e8 ?? ?? ?? ?? 48 63 c8 48 c1 e1 06 49 8b d6 48 87 14 39 48 8b 87 00 10 00 00 90 48 3b d0 73 0d 48 8b 8f 40 10 00 00 ff 15 ?? ?? ?? ?? 48 8b 7e 10 90 44 39 26 0f 85 ?? ?? ?? ?? 48 8d 46 18 8b 4e 08 48 89 45 bf 89 4d c7 41 3b 4d 08 75 70 49 8b d5 48 8d 4d bf e8 ?? ?? ?? ?? 85 c0 75 60 8b 46 04 90 85 c0 7e 14 8b d0 8d 48 01 f0 0f b1 4e 04 75 f0 85 d2 0f 85 ?? ?? ?? ?? e8 ?? ?? ?? ?? 48 63 c8 48 c1 e1 06 49 c7 c6 ff ff ff ff 49 8b d6 4a 87 14 39 49 8b 87 00 10 00 00 90 48 3b d0 48 8b 7c 24 20 0f 83 ?? ?? ?? ?? 49 8b 8f 40 10 00 00 ff 15 ?? ?? ?? ?? e9 ?? ?? ?? ?? 77 23 48 83 c6 10 48 89 74 24 28 48 8b df 48 8b c7 48 c1 e8 20 49 c7 c6 ff ff ff ff a8 01 75 11 e9 ?? ?? ?? ?? 48 8b 74 24 28 49 c7 c6 ff ff ff ff 48 8b 7c 24 20 80 7d 0f 00 75 32 4c 8d 4d f7 45 8b c4 48 8d 55 cf 48 8b 4d e7 e8 ?? ?? ?? ?? 48 8b 4d d7 48 89 4d 17 48 8b 55 cf 48 89 55 07 c6 45 0f 01 90 c7 42 04 01 00 00 00 eb 08 48 8b 4d 17 48 8b 55 07 48 8b c3 48 c1 e8 20 a8 02 75 13 90 48 89 5a 10 48 8b c3 f0 48 0f b1 0e 0f 84 ?? ?? ?? ?? e8 ?? ?? ?? ?? 48 63 c8 48 c1 e1 06 49 8b d6 4a 87 14 39 49 8b 87 00 10 00 00 90 48 3b d0 0f 83 ?? ?? ?? ?? 49 8b 8f 40 10 00 00 ff 15 ?? ?? ?? ?? e9 ?? ?? ?? ?? 48 8b 7d 87 89 1f e8 ?? ?? ?? ?? 48 63 d0 48 c1 e2 06 48 c7 c1 ff ff ff ff 4a 87 0c 3a 49 8b 97 00 10 00 00 90 48 3b ca 73 0e 49 8b 8f 40 10 00 00 ff 15 ?? ?? ?? ?? 90 80 7d 0f 00 74 0d 48 8d 55 17 48 8b 4d e7 e8 ?? ?? ?? ?? 48 8b c7 eb 69 48 8b 45 17 c6 45 0f 00 48 c7 44 24 20 00 00 00 00 c7 44 24 24 01 00 00 00 48 8b 4c 24 20 48 89 4d 17 48 8b 5d 87 89 03",
        },
    ),
    (
        "strings.found",
        Pattern {
            address: Address::At(617),
            code: "b8 01 80 00 80 41 f7 e4 c1 ea 0f 69 c2 ff ff 00 00 41 8b cc 2b c8 48 63 c1 48 05 18 02 00 00 49 8d 3c c7 48 89 7c 24 20 49 8b 87 80 10 00 00 48 89 45 e7 44 89 65 ef 41 0f 10 45 00 0f 11 45 f7 88 5d 0f 48 89 5d 17 c7 45 1b 01 00 00 00 4c 89 7d df 49 c7 c6 ff ff ff ff e8 ?? ?? ?? ?? 48 63 c8 48 c1 e1 06 49 8b 87 00 10 00 00 90 90 4a 89 04 39 48 8b 1f 90 48 8b f7 48 89 7c 24 28 48 8b c3 48 c1 e8 20 a8 01 0f 85 ?? ?? ?? ?? 8b fb 66 90 8b c7 83 e0 0f 48 8d 3c c0 48 c1 e7 09 49 03 bf 80 10 00 00 e8 ?? ?? ?? ?? 48 63 c8 48 c1 e1 06 48 8b 87 00 10 00 00 90 90 48 89 04 39 48 8b 8f 40 11 00 00 90 48 8b c3 48 c1 e8 04 0f b7 c0 8b f3 48 c1 ee 14 48 0f af b7 88 10 00 00 48 03 34 c1 e8 ?? ?? ?? ?? 48 63 c8 48 c1 e1 06 49 8b d6 48 87 14 39 48 8b 87 00 10 00 00 90 48 3b d0 73 0d 48 8b 8f 40 10 00 00 ff 15 ?? ?? ?? ?? 48 8b 7e 10 90 44 39 26 0f 85 ?? ?? ?? ?? 48 8d 46 18 8b 4e 08 48 89 45 bf 89 4d c7 41 3b 4d 08 75 70 49 8b d5 48 8d 4d bf e8 ?? ?? ?? ?? 85 c0 75 60 8b 46 04 90 85 c0 7e 14 8b d0 8d 48 01 f0 0f b1 4e 04 75 f0 85 d2 0f 85 ?? ?? ?? ?? e8 ?? ?? ?? ?? 48 63 c8 48 c1 e1 06 49 c7 c6 ff ff ff ff 49 8b d6 4a 87 14 39 49 8b 87 00 10 00 00 90 48 3b d0 48 8b 7c 24 20 0f 83 ?? ?? ?? ?? 49 8b 8f 40 10 00 00 ff 15 ?? ?? ?? ?? e9 ?? ?? ?? ?? 77 23 48 83 c6 10 48 89 74 24 28 48 8b df 48 8b c7 48 c1 e8 20 49 c7 c6 ff ff ff ff a8 01 75 11 e9 ?? ?? ?? ?? 48 8b 74 24 28 49 c7 c6 ff ff ff ff 48 8b 7c 24 20 80 7d 0f 00 75 32 4c 8d 4d f7 45 8b c4 48 8d 55 cf 48 8b 4d e7 e8 ?? ?? ?? ?? 48 8b 4d d7 48 89 4d 17 48 8b 55 cf 48 89 55 07 c6 45 0f 01 90 c7 42 04 01 00 00 00 eb 08 48 8b 4d 17 48 8b 55 07 48 8b c3 48 c1 e8 20 a8 02 75 13 90 48 89 5a 10 48 8b c3 f0 48 0f b1 0e 0f 84 ?? ?? ?? ?? e8 ?? ?? ?? ?? 48 63 c8 48 c1 e1 06 49 8b d6 4a 87 14 39 49 8b 87 00 10 00 00 90 48 3b d0 0f 83 ?? ?? ?? ?? 49 8b 8f 40 10 00 00 ff 15 ?? ?? ?? ?? e9 ?? ?? ?? ?? 48 8b 7d 87 89 1f e8 ?? ?? ?? ?? 48 63 d0 48 c1 e2 06 48 c7 c1 ff ff ff ff 4a 87 0c 3a 49 8b 97 00 10 00 00 90 48 3b ca 73 0e 49 8b 8f 40 10 00 00 ff 15 ?? ?? ?? ?? 90 80 7d 0f 00 74 0d 48 8d 55 17 48 8b 4d e7 e8 ?? ?? ?? ?? 48 8b c7 eb 69 48 8b 45 17 c6 45 0f 00 48 c7 44 24 20 00 00 00 00 c7 44 24 24 01 00 00 00 48 8b 4c 24 20 48 89 4d 17 48 8b 5d 87 89 03",
        },
    ),
    (
        "strings.added",
        Pattern {
            address: Address::At(731),
            code: "b8 01 80 00 80 41 f7 e4 c1 ea 0f 69 c2 ff ff 00 00 41 8b cc 2b c8 48 63 c1 48 05 18 02 00 00 49 8d 3c c7 48 89 7c 24 20 49 8b 87 80 10 00 00 48 89 45 e7 44 89 65 ef 41 0f 10 45 00 0f 11 45 f7 88 5d 0f 48 89 5d 17 c7 45 1b 01 00 00 00 4c 89 7d df 49 c7 c6 ff ff ff ff e8 ?? ?? ?? ?? 48 63 c8 48 c1 e1 06 49 8b 87 00 10 00 00 90 90 4a 89 04 39 48 8b 1f 90 48 8b f7 48 89 7c 24 28 48 8b c3 48 c1 e8 20 a8 01 0f 85 ?? ?? ?? ?? 8b fb 66 90 8b c7 83 e0 0f 48 8d 3c c0 48 c1 e7 09 49 03 bf 80 10 00 00 e8 ?? ?? ?? ?? 48 63 c8 48 c1 e1 06 48 8b 87 00 10 00 00 90 90 48 89 04 39 48 8b 8f 40 11 00 00 90 48 8b c3 48 c1 e8 04 0f b7 c0 8b f3 48 c1 ee 14 48 0f af b7 88 10 00 00 48 03 34 c1 e8 ?? ?? ?? ?? 48 63 c8 48 c1 e1 06 49 8b d6 48 87 14 39 48 8b 87 00 10 00 00 90 48 3b d0 73 0d 48 8b 8f 40 10 00 00 ff 15 ?? ?? ?? ?? 48 8b 7e 10 90 44 39 26 0f 85 ?? ?? ?? ?? 48 8d 46 18 8b 4e 08 48 89 45 bf 89 4d c7 41 3b 4d 08 75 70 49 8b d5 48 8d 4d bf e8 ?? ?? ?? ?? 85 c0 75 60 8b 46 04 90 85 c0 7e 14 8b d0 8d 48 01 f0 0f b1 4e 04 75 f0 85 d2 0f 85 ?? ?? ?? ?? e8 ?? ?? ?? ?? 48 63 c8 48 c1 e1 06 49 c7 c6 ff ff ff ff 49 8b d6 4a 87 14 39 49 8b 87 00 10 00 00 90 48 3b d0 48 8b 7c 24 20 0f 83 ?? ?? ?? ?? 49 8b 8f 40 10 00 00 ff 15 ?? ?? ?? ?? e9 ?? ?? ?? ?? 77 23 48 83 c6 10 48 89 74 24 28 48 8b df 48 8b c7 48 c1 e8 20 49 c7 c6 ff ff ff ff a8 01 75 11 e9 ?? ?? ?? ?? 48 8b 74 24 28 49 c7 c6 ff ff ff ff 48 8b 7c 24 20 80 7d 0f 00 75 32 4c 8d 4d f7 45 8b c4 48 8d 55 cf 48 8b 4d e7 e8 ?? ?? ?? ?? 48 8b 4d d7 48 89 4d 17 48 8b 55 cf 48 89 55 07 c6 45 0f 01 90 c7 42 04 01 00 00 00 eb 08 48 8b 4d 17 48 8b 55 07 48 8b c3 48 c1 e8 20 a8 02 75 13 90 48 89 5a 10 48 8b c3 f0 48 0f b1 0e 0f 84 ?? ?? ?? ?? e8 ?? ?? ?? ?? 48 63 c8 48 c1 e1 06 49 8b d6 4a 87 14 39 49 8b 87 00 10 00 00 90 48 3b d0 0f 83 ?? ?? ?? ?? 49 8b 8f 40 10 00 00 ff 15 ?? ?? ?? ?? e9 ?? ?? ?? ?? 48 8b 7d 87 89 1f e8 ?? ?? ?? ?? 48 63 d0 48 c1 e2 06 48 c7 c1 ff ff ff ff 4a 87 0c 3a 49 8b 97 00 10 00 00 90 48 3b ca 73 0e 49 8b 8f 40 10 00 00 ff 15 ?? ?? ?? ?? 90 80 7d 0f 00 74 0d 48 8d 55 17 48 8b 4d e7 e8 ?? ?? ?? ?? 48 8b c7 eb 69 48 8b 45 17 c6 45 0f 00 48 c7 44 24 20 00 00 00 00 c7 44 24 24 01 00 00 00 48 8b 4c 24 20 48 89 4d 17 48 8b 5d 87 89 03",
        },
    ),
    (
        "name_release",
        Pattern {
            address: Address::At(44),
            code: "f0 0f c1 48 04 83 f9 01 0f 85 ?? ?? ?? ?? 8b 08 b8 01 80 00 80 f7 e1 c1 ea 0f 69 c2 ff ff 00 00 2b c8 48 63 f1 48 81 c6 18 02 00 00 49 8d 34 f7 48 89 74 24 20 4c 89 7c 24 28 e8 ?? ?? ?? ?? 48 63 c8 48 c1 e1 06 49 8b 87 00 10 00 00 90 90 4a 89 04 39 48 c7 84 24 90 00 00 00 00 00 00 00 c7 84 24 94 00 00 00 01 00 00 00 48 8b 1e 90 4c 8b f6 33 f6 45 32 ed 48 8b c3 48 c1 e8 20 a8 01",
        },
    ),
    (
        "pak_loops 0",
        Pattern {
            address: Address::At(0),
            code: "48 8b 5f 10 8b 47 1c 48 8d 3c c3 48 3b df 74 3a 44 0f b6 7c 24 30 0f 1f 00 48 8b 03 48 8b 48 40 48 85 c9 74 19 48 8d 44 24 58 48 89 44 24 20 45 0f b6 cf 4d 8b c5 49 8b d4",
        },
    ),
    (
        "pak_loops 1",
        Pattern {
            address: Address::At(0),
            code: "48 8b 5f 10 8b 47 1c 48 8d 3c c3 48 3b df 74 36 0f 1f 84 00 00 00 00 00 48 8b 03 48 8b 48 40 48 85 c9 74 19 48 8d 44 24 38 48 89 44 24 20 45 0f b6 cd 4d 8b c4 49 8b d7",
        },
    ),
    (
        "pak_loops 2",
        Pattern {
            address: Address::At(0),
            code: "48 8b 5f 10 8b 47 1c 48 8d 3c c3 48 3b df 74 2f 66 66 0f 1f 84 00 00 00 00 00 48 8b 03 48 8b 48 40 48 85 c9 74 10 4c 8d 4c 24 38 45 33 c0 49 8b d6 e8 ?? ?? ?? ?? 48 83 c3 08 48 3b df 75 db 4c 63 7c 24 44",
        },
    ),
    (
        "pak_loops 3",
        Pattern {
            address: Address::At(0),
            code: "48 8b 5f 10 8b 47 1c 48 8d 3c c3 48 3b df 74 25 48 8b 03 48 8b 48 40 48 85 c9 74 10 4c 8d 4c 24 40 41 b0 01 49 8b d6 e8 ?? ?? ?? ??",
        },
    ),
    (
        "pak_loops 4",
        Pattern {
            address: Address::At(0),
            code: "48 8b 5f 10 8b 47 1c 48 8d 3c c3 48 3b df 74 2c 0f 1f 84 00 00 00 00 00 48 8b 03 48 8b 48 40 48 85 c9 74 0f 4c 8d 4d d8 41 b0 01 49 8b d6 e8 ?? ?? ?? ??",
        },
    ),
    (
        "pak_loops 5",
        Pattern {
            address: Address::At(0),
            code: "48 8b 5f 10 8b 47 1c 48 8d 3c c3 48 3b df 74 24 48 8b 03 48 8b 48 40 48 85 c9 74 0f 4c 8d 4d d0 45 33 c0 49 8b d6 e8 ?? ?? ?? ??",
        },
    ),
    (
        "pak_loops 6",
        Pattern {
            address: Address::At(0),
            code: "48 8b 5f 10 8b 47 1c 48 8d 3c c3 48 3b df 74 31 66 66 66 0f 1f 84 00 00 00 00 00 48 8b 03 48 8b 48 40 48 85 c9 74 11 4c 8d 4c 24 38 45 33 c0 48 8d 55 e0 e8 ?? ?? ?? ??",
        },
    ),
    (
        "pak_loops 7",
        Pattern {
            address: Address::At(44),
            code: "49 8b cf 41 83 7f 14 10 72 03 49 8b 0f 41 8b 47 10 48 89 4d a7 89 45 af 48 8d be 90 00 00 00 48 89 7d bf 48 8b cf e8 ?? ?? ?? ?? 90 48 8b 5e 10 8b 46 1c 48 8d 34 c3 48 3b f3 74 30 90 c7 44 24 20 00 00 00 00 4c 8d 45 a7 48 8d 55 d7 48 8b 0b e8 ?? ?? ?? ??",
        },
    ),
    (
        "pak_loops 8",
        Pattern {
            address: Address::At(0),
            code: "48 8b 5e 10 8b 46 1c 48 8d 34 c3 48 3b f3 74 5d 48 8b 0b 49 8b c6 41 83 7e 14 10 72 03 49 8b 06 48 89 44 24 40 41 8b 46 10 89 44 24 48 48 8b 49 40 48 85 c9 74 15 45 33 c9 41 b0 01 48 8d 54 24 40 e8 ?? ?? ?? ??",
        },
    ),
    (
        "pak_index",
        Pattern {
            address: Address::At(0),
            code: "8b 57 0c 48 3b d6 76 17 90 48 8b 07 48 8d 0c d0 48 8b 41 f8 48 89 01 48 ff ca 48 3b d6 77 ea ff 47 0c 48 8b 07 4c 89 3c f0 49 8b c7 48 8b 9c 24 88 00 00 00",
        },
    ),
    (
        "fade.start",
        Pattern {
            address: Address::At(0),
            code: "4c 8b c6 48 8d 54 24 60 48 8d 4c 24 70 e8 ?? ?? ?? ?? 48 0f bf 06 66 85 c0 0f 85 ?? ?? ?? ?? 41 0f b6 44 24 f8",
        },
    ),
    (
        "fade.next",
        Pattern {
            address: Address::At(0),
            code: "48 83 c6 02 49 83 c4 0c 49 3b f7 0f 85 ?? ?? ?? ?? 83 7c 24 78 00 74 26",
        },
    ),
    (
        "fade.common",
        Pattern {
            address: Address::At(0),
            code: "f3 41 0f 10 4c 24 fc f3 0f 10 83 40 0a 00 00 0f 2e c1 7a 02 74 22 f3 0f 11 8b 40 0a 00 00 4c 8d 83 44 0a 00 00 48 8b 93 38 0a 00 00 48 8b 0d ?? ?? ?? ?? e8 ?? ?? ?? ?? 41 0f b6 04 24",
        },
    ),
    (
        "fade.player",
        Pattern {
            address: Address::At(0),
            code: "f3 41 0f 10 4c 24 fc f3 0f 10 87 88 07 00 00 0f 2e c1 7a 02 74 22 f3 0f 11 8f 88 07 00 00 4c 8d 87 8c 07 00 00 48 8b 97 80 07 00 00 48 8b 0d ?? ?? ?? ?? e8 ?? ?? ?? ?? 41 0f b6 04 24",
        },
    ),
    (
        "worker_spin",
        Pattern {
            address: Address::At(0),
            code: "ba f4 01 00 00 48 83 f8 01 48 0f 47 ca 49 89 4d 20 e8 ?? ?? ?? ?? 48 89 74 24 20",
        },
    ),
    (
        "tables.textures",
        Pattern {
            address: Address::At(0),
            code: "e8 ?? ?? ?? ?? 48 8b 45 ef 84 c0 75 1a 41 8b 07 0f 57 c0 33 c9 0f 11 03",
        },
    ),
    (
        "tables.textures",
        Pattern {
            address: Address::At(28),
            code: "48 8d 4d 97 e8 ?? ?? ?? ?? 48 8d 4d f7 e8 ?? ?? ?? ?? 4c 8d 45 87 41 8b d6 48 8b ce e8 ?? ?? ?? ??",
        },
    ),
    (
        "tables.names",
        Pattern {
            address: Address::At(0),
            code: "e8 ?? ?? ?? ?? 90 83 7d d4 10 72 11 e8 ?? ?? ?? ?? 48 8b 55 c0 48 8b c8 e8 ?? ?? ?? ?? 49 8b c6",
        },
    ),
    (
        "tables.names",
        Pattern {
            address: Address::At(25),
            code: "48 8d 4d c0 e8 ?? ?? ?? ?? 90 4c 8d 4d c0 4c 8d 45 a0 49 8b d6 48 8d 4e 58 e8 ?? ?? ?? ??",
        },
    ),
    (
        "threads.cleanup",
        Pattern {
            address: Address::At(0),
            code: "48 8b c4 48 89 58 08 48 89 68 10 48 89 70 18 48 89 78 20 41 56 48 83 ec 20 83 fa 03",
        },
    ),
    (
        "threads.get_allocator",
        Pattern {
            address: Address::Code(10, 0),
            code: "90 4c 8b 33 f0 41 ff 45 18 e8 ?? ?? ?? ?? 48 c7 44 24 20 10 00 00 00 ba 50 00 00 00 48 8b c8 e8 ?? ?? ?? ?? 48 8b f0 48 89 44 24 30 48 85 c0",
        },
    ),
    (
        "ticks.server_call",
        Pattern {
            address: Address::At(0),
            code: "e8 ?? ?? ?? ?? 43 ff 0c 27 0f b6 46 30 90 84 c0 74 1b 33 c0 86 46 30 48 8d 4e 20",
        },
    ),
    (
        "ticks.server_call",
        Pattern {
            address: Address::At(23),
            code: "49 8b 06 48 89 86 c0 00 00 00 49 8b ce ff 15 ?? ?? ?? ?? 48 8d 4e 78 e8 ?? ?? ?? ??",
        },
    ),
    (
        "ticks.client_call",
        Pattern {
            address: Address::At(0),
            code: "e8 ?? ?? ?? ?? 48 8b 87 10 01 00 00 48 2b 87 18 01 00 00 0f 57 c9 f2 48 0f 2a c8",
        },
    ),
    (
        "ticks.client_call",
        Pattern {
            address: Address::At(23),
            code: "48 8b 01 48 89 87 18 01 00 00 ff 15 ?? ?? ?? ?? 48 8d 8f d0 00 00 00 e8 ?? ?? ?? ??",
        },
    ),
    (
        "ticks limiter",
        Pattern {
            address: Address::At(11),
            code: "48 c7 41 20 00 00 00 00 48 8b d9 48 8b 41 18 48 85 c0 0f 8e ?? ?? ?? ??",
        },
    ),
];
