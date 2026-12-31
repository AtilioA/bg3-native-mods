//! Finds addresses in executables that are not listed in `game.rs`, by the code around them. The same version of the
//! game from another store (GOG) has the same code in other places.

use core::slice;

use windows_sys::Win32::System::{
    Diagnostics::Debug::{IMAGE_NT_HEADERS64, IMAGE_SECTION_HEADER},
    SystemServices::IMAGE_DOS_HEADER,
};

pub(crate) use mod_core::search::{Address, Code, Pattern, find};

use crate::hot;

/// The code of the executable at `base`, without the changes that a reload of a debug build keeps.
///
/// # Safety
/// `base` must be a mapped executable that stays loaded, and nothing may change its code meanwhile.
pub(crate) unsafe fn read(base: usize) -> Option<Code> {
    // SAFETY: mapped executables start with valid headers, followed by their sections.
    unsafe {
        let dos = (base as *const IMAGE_DOS_HEADER).read();
        let headers = base.checked_add(usize::try_from(dos.e_lfanew).ok()?)?;
        let nt = (headers as *const IMAGE_NT_HEADERS64).read_unaligned();
        let sections = headers
            .checked_add(core::mem::offset_of!(IMAGE_NT_HEADERS64, OptionalHeader))?
            .checked_add(nt.FileHeader.SizeOfOptionalHeader.into())?
            as *const IMAGE_SECTION_HEADER;
        let text = (0..nt.FileHeader.NumberOfSections)
            .map(|index| sections.wrapping_add(index.into()).read_unaligned())
            .find(|section| section.Name == *b".text\0\0\0")?;
        let (start, size) = (text.VirtualAddress as usize, text.Misc.VirtualSize as usize);
        let image_size = nt.OptionalHeader.SizeOfImage as usize;
        if start.checked_add(size)? > image_size {
            return None;
        }
        let at = base.checked_add(start)?;
        let mut text = slice::from_raw_parts(at as *const u8, size).to_vec();
        hot::overlay(at, &mut text);
        Some(Code {
            text,
            start,
            image_size,
        })
    }
}
