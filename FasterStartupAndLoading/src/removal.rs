//! When a level loads, the game throws away its cached object templates, 76,000 with many mods. It takes each out of one
//! long list and looks for it from the start of the list. This looks first where the next one usually is.

use core::{
    slice,
    sync::atomic::{AtomicUsize, Ordering},
};

use crate::{
    game::Build,
    patch::{self, Splice},
};

/// `xor ecx, ecx; mov edx, [r9+0ch]; test edx, edx`, before the search: the first index, and the size of the list `r9`.
const SEARCH_START: [u8; 8] = [0x33, 0xc9, 0x41, 0x8b, 0x51, 0x0c, 0x85, 0xd2];

/// The templates of one type.
#[repr(C)]
struct List {
    templates: *const usize,
    capacity: u32,
    count: u32,
}

/// Where the last one was. Only a guess, so all lists share it.
static LAST: AtomicUsize = AtomicUsize::new(0);

/// Where the game's search starts: at `template`, or at 0 if it is not in the list.
///
/// The game goes through the templates in the order of the list, and puts the last one in the place of each it takes
/// out. So the next is one further, or, from the middle on, at the end. Templates that stay can be before them, so
/// this searches as the game does if it is elsewhere, and then knows the place for the next.
unsafe extern "system" fn start_of_search(list: *const List, template: usize) -> u32 {
    // SAFETY: the game's own list, which it has locked.
    let all = unsafe {
        let List { templates, count, .. } = list.read();
        if templates.is_null() {
            return 0;
        }
        slice::from_raw_parts(templates, count as usize)
    };
    let at = place(all, template, LAST.load(Ordering::Relaxed)).unwrap_or(0);
    LAST.store(at, Ordering::Relaxed);
    at.try_into().unwrap_or(0)
}

fn place(all: &[usize], template: usize, last: usize) -> Option<usize> {
    guess(all, template, last).or_else(|| all.iter().position(|&other| other == template))
}

fn guess(all: &[usize], template: usize, last: usize) -> Option<usize> {
    [last.wrapping_add(1), all.len().wrapping_sub(1)]
        .into_iter()
        .find(|&at| all.get(at) == Some(&template))
}

/// # Safety
/// `base` must be the executable matching `build`, and its code must not have started.
pub(crate) unsafe fn install(base: usize, build: &Build) -> Result<(), patch::Error> {
    // `push r9; sub rsp, 28h; mov rcx, r9; mov rdx, rsi`: keeps the list and aligns the stack.
    let mut code = vec![0x41, 0x51, 0x48, 0x83, 0xec, 0x28, 0x4c, 0x89, 0xc9, 0x48, 0x89, 0xf2];
    patch::call(&mut code, start_of_search as *const () as usize);
    // `add rsp, 28h; pop r9; mov ecx, eax`, then as before.
    code.extend([0x48, 0x83, 0xc4, 0x28, 0x41, 0x59, 0x89, 0xc1]);
    code.extend(SEARCH_START.iter().skip(2));
    // SAFETY: sets the registers that the replaced instructions set. The code after them sets all others that a call
    // changes, except for `r9`.
    unsafe {
        patch::splice(&[Splice {
            at: base.wrapping_add(build.template_search),
            expected: &SEARCH_START,
            code,
        }])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// As the game, with a list that it empties in order.
    #[test]
    fn finds_all_without_a_search() {
        for size in [1_usize, 2, 3, 10, 11] {
            let templates: Vec<usize> = (100..100 + size).collect();
            let mut list = templates.clone();
            // As after another list: the first is not found.
            let mut previous = 5;
            for template in templates {
                let expected = list.iter().position(|&t| t == template).unwrap();
                let found = guess(&list, template, previous);
                assert!(found == Some(expected) || (found.is_none() && expected == 0), "{size}");
                previous = found.unwrap_or(0);
                list.swap_remove(expected);
            }
        }
        assert_eq!(guess(&[], 1, 0), None);
        assert_eq!(guess(&[1, 2, 3, 4], 3, 0), None);
    }

    /// Templates of other levels, which stay, are before those that go.
    #[test]
    fn searches_once_if_some_stay() {
        for stay in [0_usize, 1, 2, 50] {
            let mut list: Vec<usize> = (0..stay + 1000).collect();
            let (mut previous, mut searches) = (7, 0);
            for template in stay..stay + 1000 {
                searches += usize::from(guess(&list, template, previous).is_none());
                let expected = list.iter().position(|&t| t == template).unwrap();
                assert_eq!(place(&list, template, previous), Some(expected));
                previous = expected;
                list.swap_remove(expected);
            }
            assert!(searches <= 1, "{stay}: {searches}");
            assert_eq!(list.len(), stay);
        }
    }

    #[test]
    fn reads_the_list() {
        assert_eq!(core::mem::offset_of!(List, count), 0xc);
        let templates = [7, 8, 9];
        let mut list = List {
            templates: templates.as_ptr(),
            capacity: 3,
            count: 3,
        };
        // SAFETY: valid lists.
        unsafe {
            assert_eq!(start_of_search(&raw const list, 9), 2);
            assert_eq!(start_of_search(&raw const list, 1), 0, "not in it");
            list.templates = core::ptr::null();
            assert_eq!(start_of_search(&raw const list, 9), 0);
        }
    }
}
