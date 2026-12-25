//! Checks the address tables against the real executables.
//!
//! `cargo test -- --ignored` with `BG3_BIN` set to the game's `bin` folder (default: the Steam folder).

#![allow(clippy::arithmetic_side_effects, reason = "an overflow should fail the test")]

use std::{collections::BTreeSet, fs, path::PathBuf};

use FasterKeyboardAndControllerUISwitching::{game::Build, patch::call_target};

fn u32_at(file: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(file[at..at + 4].try_into().unwrap())
}

fn check(name: &str) {
    let bin = std::env::var("BG3_BIN")
        .unwrap_or_else(|_| r"C:\Program Files (x86)\Steam\steamapps\common\Baldurs Gate 3\bin".into());
    let file = fs::read(PathBuf::from(bin).join(name)).unwrap();
    let nt = u32_at(&file, 0x3c) as usize;
    let build = Build::find(u32_at(&file, nt + 8), u32_at(&file, nt + 24 + 56)).expect("unknown game version");
    assert!(build.name.starts_with(name));

    // .text is the first section.
    let section = nt + 24 + usize::from(u16::from_le_bytes([file[nt + 20], file[nt + 21]]));
    assert_eq!(&file[section..section + 5], b".text");
    let delta = u32_at(&file, section + 12) - u32_at(&file, section + 20);
    let code = |rva: u32, length: usize| {
        let at = (rva - delta) as usize;
        &file[at..at + length]
    };

    let sites = build.call_sites();
    assert_eq!(sites.len(), 20);
    assert_eq!(sites.iter().map(|site| site.at).collect::<BTreeSet<_>>().len(), 20);
    // Not redirected, but called by the mod.
    for site in sites.into_iter().chain([
        build.tooltips_reset,
        build.unsubscribe_styles,
        build.parser_ctor,
        build.parser_dtor,
        build.uri_ctor,
    ]) {
        let bytes = code(site.at, 5).try_into().unwrap();
        assert_eq!(
            call_target(site.at as usize, bytes),
            Some(site.target as usize),
            "{site:x?}"
        );
    }
    assert_eq!(code(build.set_styles, 11), build.set_styles_bytes);
    // mov rdx, [rcx+0x20]; mov rcx, [rcx+0x18]; jmp: the handle and the list it unsubscribes from.
    assert_eq!(
        code(build.unsubscribe, 9),
        [0x48, 0x8b, 0x51, 0x20, 0x48, 0x8b, 0x49, 0x18, 0xe9]
    );
}

#[test]
#[ignore = "needs the game"]
fn directx_11() {
    check("bg3_dx11.exe");
}

#[test]
#[ignore = "needs the game"]
fn vulkan() {
    check("bg3.exe");
}
