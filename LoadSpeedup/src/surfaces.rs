//! At the end of a load the client marks up to 10,000 tiles of surfaces per tick. For each tile it goes through the
//! level's list of surfaces to find the one with the tile's number. This remembers where in the list it was.

use core::ptr;
use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering};

use crate::patch::{self, Splice};

/// Adding and removing a tile: the search, from loading the list to its result in `r9`.
const ADD: usize = 0x1be_5cce;
const REMOVE: usize = 0x1be_5ee5;
/// What a search without a result returns.
const NONE: usize = 0x5ef_15f8;

/// `mov rcx, [r9+2c8h]`, with the number in `r8d`.
const ADD_LIST: [u8; 7] = [0x49, 0x8b, 0x89, 0xc8, 2, 0, 0];
/// `mov rcx, [rdx+2c8h]`
const REMOVE_LIST: [u8; 7] = [0x48, 0x8b, 0x8a, 0xc8, 2, 0, 0];

static BASE: AtomicUsize = AtomicUsize::new(0);
/// Places in the list, by the last bits of the number. Checked before use.
static PLACES: [AtomicU32; 1024] = [const { AtomicU32::new(0) }; 1024];

#[repr(C)]
struct List {
    start: *const *const Surface,
    capacity: u32,
    length: u32,
}

#[repr(C)]
struct Surface {
    other: [u8; 0x28],
    number: u32,
}

/// The game's loop after loading the list. `none` is the operand that points at [`NONE`].
fn search(jump_over: u8, none: i32) -> Vec<u8> {
    let mut code = vec![0x48, 0x8b, 0x01, 0x48, 0x85, 0xc0, 0x74, jump_over];
    code.extend([0x48, 0x63, 0x49, 0x0c, 0x48, 0x8d, 0x14, 0xc8, 0x48, 0x3b, 0xc2, 0x74]);
    if jump_over == 0x25 {
        code.extend([0x18, 0x66, 0x0f, 0x1f, 0x44, 0, 0]);
    } else {
        code.push(0x12);
    }
    code.extend([0x4c, 0x8b, 0x08, 0x45, 0x39, 0x41, 0x28, 0x74, 0x10]);
    code.extend([0x48, 0x83, 0xc0, 8, 0x48, 0x3b, 0xc2, 0x75, 0xee, 0x4c, 0x8d, 0x0d]);
    code.extend(none.to_le_bytes());
    code
}

/// # Safety
/// `base` must be the supported executable, and its code must not have started.
pub(crate) unsafe fn install(base: usize) -> Result<(), patch::Error> {
    BASE.store(base, Ordering::Relaxed);
    let place = |list: [u8; 7]| {
        // `push r11; push r10; sub rsp, 20h`: the stack is aligned here, and only these two registers are still needed.
        let mut code = vec![0x41, 0x53, 0x41, 0x52, 0x48, 0x83, 0xec, 0x20];
        code.extend(list);
        code.extend([0x44, 0x89, 0xc2]); // mov edx, r8d
        patch::call(&mut code, find as *const () as usize);
        code.extend([0x49, 0x89, 0xc1]); // mov r9, rax
        code.extend([0x48, 0x83, 0xc4, 0x20, 0x41, 0x5a, 0x41, 0x5b]);
        code
    };
    let add = [ADD_LIST.to_vec(), search(0x25, 0x430_b8ef)].concat();
    let remove = [REMOVE_LIST.to_vec(), search(0x1f, 0x430_b6de)].concat();
    // SAFETY: the new code leaves the same result in `r9`; the code after it sets every other register it uses, except
    // those saved above.
    unsafe {
        patch::splice(&[
            Splice {
                at: base.wrapping_add(ADD),
                expected: &add,
                code: place(ADD_LIST),
            },
            Splice {
                at: base.wrapping_add(REMOVE),
                expected: &remove,
                code: place(REMOVE_LIST),
            },
        ])
    }
}

unsafe extern "system" fn find(list: *const List, number: u32) -> *const Surface {
    // SAFETY: the game's list, which it reads the same way here.
    unsafe { find_in(&*list, number) }
        .unwrap_or_else(|| BASE.load(Ordering::Relaxed).wrapping_add(NONE) as *const Surface)
}

/// # Safety
/// `list` must be valid.
unsafe fn find_in(list: &List, number: u32) -> Option<*const Surface> {
    if list.start.is_null() {
        return None;
    }
    // SAFETY: every entry up to the length is a surface (caller).
    let at = |place: u32| unsafe {
        let surface = ptr::read(list.start.wrapping_add(place as usize));
        ((*surface).number == number).then_some(surface)
    };
    let known = PLACES.get(number as usize & 0x3ff)?;
    let place = known.load(Ordering::Relaxed);
    if place < list.length
        && let Some(surface) = at(place)
    {
        return Some(surface);
    }
    let (found, surface) = (0..list.length).find_map(|index| Some((index, at(index)?)))?;
    known.store(found, Ordering::Relaxed);
    Some(surface)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_surfaces_after_the_list_changes() {
        let surface = |number| Surface {
            other: [0; 0x28],
            number,
        };
        let surfaces = [5, 6, 1029, 7].map(surface);
        let find = |order: &[usize], number| {
            let entries: Vec<*const Surface> = order.iter().map(|&index| &raw const surfaces[index]).collect();
            let list = List {
                start: entries.as_ptr(),
                capacity: 0,
                length: u32::try_from(entries.len()).unwrap(),
            };
            // SAFETY: built above.
            unsafe { find_in(&list, number).map(|found| (*found).number) }
        };
        for order in [&[0, 1, 2, 3][..], &[3, 2, 1, 0], &[2, 0], &[0]] {
            for number in [5, 1029, 6, 7, 8, 5] {
                let expected = order.iter().any(|&index| surfaces[index].number == number);
                assert_eq!(find(order, number), expected.then_some(number));
            }
        }
    }
}
