//! The game maps and unmaps a view for every file it reads from a pak. This keeps one view of the whole pak instead.

use core::{ffi::c_void, mem};
use std::sync::{
    PoisonError, RwLock,
    atomic::{AtomicU64, Ordering},
};

use windows_sys::{
    Win32::{
        Foundation::{CloseHandle, HANDLE, TRUE},
        System::{
            Memory::{
                FILE_MAP_READ, MEMORY_BASIC_INFORMATION, MEMORY_MAPPED_VIEW_ADDRESS, MapViewOfFile, UnmapViewOfFile,
                VirtualQuery,
            },
            ProcessStatus::GetMappedFileNameW,
            Threading::GetCurrentProcess,
        },
    },
    core::BOOL,
};

use crate::image::{self, Import};

/// One file mapping of the game.
struct Mapping {
    handle: usize,
    /// Start and size of our view, or `None` if the file is not a pak.
    view: Option<(usize, usize)>,
}

#[derive(Default)]
struct State {
    /// Mappings whose handle is open.
    open: Vec<Mapping>,
    /// All views ever kept. They stay mapped, because the game may still read from them.
    views: Vec<(usize, usize)>,
}

static STATE: RwLock<State> = RwLock::new(State {
    open: Vec::new(),
    views: Vec::new(),
});
static SERVED: AtomicU64 = AtomicU64::new(0);

/// # Safety
/// As [`image::replace`].
pub(crate) unsafe fn install(base: usize) -> bool {
    // Unmap and close first: they change nothing until a view is kept.
    // SAFETY: same signatures (caller for the rest).
    unsafe {
        image::replace(base, Import::UnmapViewOfFile, unmap as *const () as usize)
            && image::replace(base, Import::CloseHandle, close as *const () as usize)
            && image::replace(base, Import::MapViewOfFile, map as *const () as usize)
    }
}

/// A view of the whole file, if it is a pak.
///
/// # Safety
/// `handle` must be a readable file mapping.
unsafe fn map_pak(handle: HANDLE) -> Option<(usize, usize)> {
    // SAFETY: a file mapping (caller); the buffers have the sizes given.
    unsafe {
        let view = MapViewOfFile(handle, FILE_MAP_READ, 0, 0, 0);
        if view.Value.is_null() {
            return None;
        }
        let mut name = [0_u16; 1024];
        let length = GetMappedFileNameW(GetCurrentProcess(), view.Value, name.as_mut_ptr(), 1024);
        let mut region = MEMORY_BASIC_INFORMATION::default();
        let known = VirtualQuery(view.Value, &raw mut region, mem::size_of_val(&region));
        let name = String::from_utf16_lossy(name.get(..length as usize).unwrap_or_default());
        if known != 0 && name.to_ascii_lowercase().ends_with(".pak") {
            return Some((view.Value as usize, region.RegionSize));
        }
        UnmapViewOfFile(view);
        None
    }
}

/// The address of a part of a view, if it lies inside.
fn part((start, size): (usize, usize), offset: usize, length: usize) -> Option<usize> {
    let end = offset.checked_add(length)?;
    (length != 0 && end <= size).then(|| start.checked_add(offset))?
}

unsafe extern "system" fn map(handle: HANDLE, access: u32, high: u32, low: u32, length: usize) -> *mut c_void {
    if access == FILE_MAP_READ {
        let key = handle as usize;
        let find = |state: &State| state.open.iter().find(|m| m.handle == key).map(|m| m.view);
        let known = find(&STATE.read().unwrap_or_else(PoisonError::into_inner));
        let view = known.unwrap_or_else(|| {
            let mut state = STATE.write().unwrap_or_else(PoisonError::into_inner);
            find(&state).unwrap_or_else(|| {
                // SAFETY: the game asks to map this handle for reading.
                let view = unsafe { map_pak(handle) };
                state.open.push(Mapping { handle: key, view });
                state.views.extend(view);
                view
            })
        });
        let offset = (u64::from(high) << 32 | u64::from(low)).try_into().ok();
        if let Some(address) = view.zip(offset).and_then(|(view, offset)| part(view, offset, length)) {
            let served = SERVED.fetch_add(1, Ordering::Relaxed).wrapping_add(1);
            if served.is_power_of_two() && served >= 1024 {
                crate::log(format_args!("keep_paks: {served} views served"));
            }
            return address as *mut c_void;
        }
    }
    // SAFETY: the original call.
    unsafe { MapViewOfFile(handle, access, high, low, length) }.Value
}

unsafe extern "system" fn unmap(address: *const c_void) -> BOOL {
    let at = address as usize;
    let state = STATE.read().unwrap_or_else(PoisonError::into_inner);
    let kept = state
        .views
        .iter()
        .any(|&(start, size)| at.checked_sub(start).is_some_and(|offset| offset < size));
    drop(state);
    if kept {
        return TRUE;
    }
    // SAFETY: the original call.
    unsafe {
        UnmapViewOfFile(MEMORY_MAPPED_VIEW_ADDRESS {
            Value: address.cast_mut(),
        })
    }
}

unsafe extern "system" fn close(handle: HANDLE) -> BOOL {
    let key = handle as usize;
    let state = STATE.read().unwrap_or_else(PoisonError::into_inner);
    let known = state.open.iter().any(|mapping| mapping.handle == key);
    drop(state);
    if known {
        // Forget it before Windows can reuse the number.
        let mut state = STATE.write().unwrap_or_else(PoisonError::into_inner);
        state.open.retain(|mapping| mapping.handle != key);
    }
    // SAFETY: the original call.
    unsafe { CloseHandle(handle) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::ptr;
    use std::{env, fs, os::windows::io::AsRawHandle, process, slice, thread};
    use windows_sys::Win32::System::Memory::{CreateFileMappingW, PAGE_READONLY};

    #[test]
    fn keeps_paks_and_nothing_else() {
        let data: Vec<u8> = (0..300_000_u32).map(|i| (i / 7).to_le_bytes()[0]).collect();
        let root = env::temp_dir().join(format!("load-speedup-paks-{}", process::id()));
        fs::create_dir_all(&root).unwrap();
        for (name, kept) in [("a.PAK", true), ("b.lsv", false)] {
            let path = root.join(name);
            fs::write(&path, &data).unwrap();
            let file = fs::File::open(&path).unwrap();
            // SAFETY: a mapping of our own file; every slice lies inside it.
            unsafe {
                let handle = CreateFileMappingW(file.as_raw_handle(), ptr::null(), PAGE_READONLY, 0, 0, ptr::null());
                assert!(!handle.is_null());
                let mapping = handle as usize;
                let read = |offset: usize, length: usize| {
                    let view = map(
                        mapping as HANDLE,
                        FILE_MAP_READ,
                        0,
                        u32::try_from(offset).unwrap(),
                        length,
                    );
                    assert!(!view.is_null());
                    assert_eq!(
                        slice::from_raw_parts(view.cast::<u8>(), length),
                        &data[offset..offset + length]
                    );
                    view as usize
                };
                thread::scope(|scope| {
                    for _ in 0..8 {
                        scope.spawn(move || {
                            for i in 0..200 {
                                let view = read(i % 5 * 0x1_0000, 100 + i);
                                assert_eq!(unmap(view as *const c_void), TRUE);
                            }
                        });
                    }
                });
                let first = read(0, 10);
                if kept {
                    assert_eq!(read(0x1_0000, 10), first + 0x1_0000);
                }
                assert!(
                    map(handle, FILE_MAP_READ, 0, 0x1_0000, 1 << 30).is_null(),
                    "past the end fails as before"
                );
                assert_eq!(close(handle), TRUE);
                let state = STATE.read().unwrap();
                assert!(state.open.iter().all(|m| m.handle != mapping));
                assert_eq!(state.views.len(), 1);
            }
        }
    }
}
