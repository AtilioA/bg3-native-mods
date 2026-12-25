//! For every line of a stats file, and again for every pattern it compares the line with, the game clears 32 text
//! slots of 4 KB each and then fills a few of them. An empty first byte is all an unused slot needs.

use core::{ffi::c_void, slice};

use crate::patch::{self, Redirect, Splice};

/// Import thunk of `memset`, and the calls in the line splitter that clear slot 0, slots 1 to 31, and the whole line.
const MEMSET: usize = 0x4e6_7cca;
const CALLS: [usize; 3] = [0x3c7_16cb, 0x3c7_16df, 0x3c7_16f3];
const SLOT: usize = 0x1000;
/// Cleared at the start of each slot. One byte would do.
const START: usize = 16;

/// Every name in the stats is kept once, and the game compares each new one with all kept ones, one at a time.
/// `mov rdx, [r12+340h]`, before that loop: the list in `rdx`, its length in `ecx`, the index 0 in `edi`, the number
/// of the name in `ebx`.
const SEARCH: usize = 0x102_ec70;
const SEARCH_START: [u8; 8] = [0x49, 0x8b, 0x94, 0x24, 0x40, 0x03, 0, 0];
/// Moves the index ahead by 8 while the next 8 do not match and are not the last ones: the game's loop does the rest,
/// and it compares one entry before it looks at the length. `rax` and
/// `xmm0` to `xmm2` are free here.
const SKIP: [u8; 52] = [
    0x66, 0x0f, 0x6e, 0xc3, // movd xmm0, ebx
    0x66, 0x0f, 0x70, 0xc0, 0, // pshufd xmm0, xmm0, 0
    0x8d, 0x47, 8, // next: lea eax, [rdi+8]
    0x3b, 0xc1, // cmp eax, ecx
    0x73, 0x24, // jae done
    0xf3, 0x0f, 0x6f, 0x0c, 0xba, // movdqu xmm1, [rdx+rdi*4]
    0x66, 0x0f, 0x76, 0xc8, // pcmpeqd xmm1, xmm0
    0xf3, 0x0f, 0x6f, 0x54, 0xba, 0x10, // movdqu xmm2, [rdx+rdi*4+10h]
    0x66, 0x0f, 0x76, 0xd0, // pcmpeqd xmm2, xmm0
    0x66, 0x0f, 0xeb, 0xca, // por xmm1, xmm2
    0x66, 0x0f, 0xd7, 0xc1, // pmovmskb eax, xmm1
    0x85, 0xc0, // test eax, eax
    0x75, 5, // jne done
    0x83, 0xc7, 8, // add edi, 8
    0xeb, 0xd5, // jmp next; done:
];

/// The same for translated text: `mov rsi, rbx; nop`, before the loop. `rsi`: the entry to look at, 16 bytes each;
/// `r15`: the end; `[rbp-31h]`: what to find. Entries differ if their first 4 bytes do.
const TEXT_SEARCH: usize = 0x102_ea4a;
const TEXT_SEARCH_START: [u8; 6] = [0x48, 0x8b, 0xf3, 0x0f, 0x1f, 0];
/// Moves on by 4 entries while none of them can match and they are not the last ones. Uses `rax` and `xmm0` to `xmm3`.
const TEXT_SKIP: [u8; 68] = [
    0x66, 0x0f, 0x6e, 0x45, 0xcf, // movd xmm0, [rbp-31h]
    0x66, 0x0f, 0x70, 0xc0, 0, // pshufd xmm0, xmm0, 0
    0x48, 0x8d, 0x46, 0x40, // next: lea rax, [rsi+40h]
    0x49, 0x3b, 0xc7, // cmp rax, r15
    0x73, 0x31, // jae done
    0x0f, 0x10, 0x0e, // movups xmm1, [rsi]
    0x0f, 0x10, 0x56, 0x10, // movups xmm2, [rsi+10h]
    0x0f, 0xc6, 0xca, 0, // shufps xmm1, xmm2, 0
    0x0f, 0x10, 0x56, 0x20, // movups xmm2, [rsi+20h]
    0x0f, 0x10, 0x5e, 0x30, // movups xmm3, [rsi+30h]
    0x0f, 0xc6, 0xd3, 0, // shufps xmm2, xmm3, 0
    0x66, 0x0f, 0x76, 0xc8, // pcmpeqd xmm1, xmm0
    0x66, 0x0f, 0x76, 0xd0, // pcmpeqd xmm2, xmm0
    0x66, 0x0f, 0xeb, 0xca, // por xmm1, xmm2
    0x66, 0x0f, 0xd7, 0xc1, // pmovmskb eax, xmm1
    0x85, 0xc0, // test eax, eax
    0x75, 6, // jne done
    0x48, 0x83, 0xc6, 0x40, // add rsi, 40h
    0xeb, 0xc6, // jmp next; done:
];

/// And for plain text: the call of the search, and what it calls.
const PLAIN_SEARCH: (usize, usize) = (0xee_0577, 0xee_4a40);

/// The parsed formulas are in a table by name, with only 13 rows: with thousands of names each search goes through
/// hundreds. `mov edx, 13` before the table is made; every later use reads the number of rows from the table.
const TABLE: usize = 0xed_8262;
const TABLE_ROWS: [u8; 5] = [0xba, 13, 0, 0, 0];
const MORE_ROWS: [u8; 5] = [0xba, 1, 0, 1, 0]; // 65537, a prime

/// The game's text: up to 15 bytes in place, more behind a pointer.
#[repr(C)]
struct Text {
    place: [u8; 16],
    length: u32,
    capacity: u32,
}

impl Text {
    /// # Safety
    /// A text of the game.
    unsafe fn bytes(&self) -> &[u8] {
        let start = if self.capacity < 16 {
            self.place.as_ptr()
        } else {
            // SAFETY: then it starts with a pointer.
            unsafe { self.place.as_ptr().cast::<*const u8>().read_unaligned() }
        };
        // SAFETY: that many bytes belong to the text (caller).
        unsafe { slice::from_raw_parts(start, self.length as usize) }
    }
}

#[repr(C)]
struct List {
    first: *const Text,
    capacity: u32,
    length: u32,
}

/// # Safety
/// As [`install`].
pub(crate) unsafe fn install_search(base: usize) -> Result<(), patch::Error> {
    let splice = |at: usize, expected: &'static [u8], skip: &[u8]| Splice {
        at: base.wrapping_add(at),
        expected,
        code: [expected, skip].concat(),
    };
    // SAFETY: both run the replaced instructions and change only what the loop after them sets itself. `find` has the
    // signature and the result of the replaced function.
    unsafe {
        patch::splice(&[
            splice(SEARCH, &SEARCH_START, &SKIP),
            splice(TEXT_SEARCH, &TEXT_SEARCH_START, &TEXT_SKIP),
        ])?;
        patch::redirect(&[Redirect {
            at: base.wrapping_add(PLAIN_SEARCH.0),
            expected: base.wrapping_add(PLAIN_SEARCH.1),
            replacement: find as *const () as usize,
        }])
    }
}

/// # Safety
/// As [`install`].
pub(crate) unsafe fn install_table(base: usize) -> Result<(), patch::Error> {
    // SAFETY: the same instruction with another number.
    unsafe {
        patch::splice(&[Splice {
            at: base.wrapping_add(TABLE),
            expected: &TABLE_ROWS,
            code: MORE_ROWS.to_vec(),
        }])
    }
}

/// Writes the address of the first equal text to `found`, or the end of the list. The game compares the bytes before
/// it looks at the length.
unsafe extern "system" fn find(found: *mut *const Text, list: *const List, wanted: *const Text) -> *mut *const Text {
    // SAFETY: valid pointers to the game's list and text; an empty list may have no memory.
    unsafe {
        let List { first, length, .. } = list.read();
        let texts = if first.is_null() {
            &[]
        } else {
            slice::from_raw_parts(first, length as usize)
        };
        let bytes = (*wanted).bytes();
        let index = texts
            .iter()
            .position(|text| text.length as usize == bytes.len() && text.bytes() == bytes);
        found.write(first.wrapping_add(index.unwrap_or(texts.len())));
    }
    found
}

/// # Safety
/// `base` must be the supported executable, and its code must not have started.
pub(crate) unsafe fn install(base: usize) -> Result<(), patch::Error> {
    // SAFETY: same signature (caller for the rest).
    unsafe {
        patch::redirect(&CALLS.map(|at| Redirect {
            at: base.wrapping_add(at),
            expected: base.wrapping_add(MEMSET),
            replacement: clear as *const () as usize,
        }))
    }
}

/// `memset` for those calls: `value` is always 0.
unsafe extern "system" fn clear(slots: *mut c_void, _value: i32, size: usize) -> *mut c_void {
    // SAFETY: the memory the game asked to clear.
    let bytes = unsafe { slice::from_raw_parts_mut(slots.cast::<u8>(), size) };
    for slot in bytes.chunks_mut(SLOT) {
        slot.iter_mut().take(START).for_each(|byte| *byte = 0);
    }
    slots
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::{hint, mem, ptr};
    use std::{env, ffi::CStr, fs, os::windows::ffi::OsStrExt, time::Instant};
    use windows_sys::Win32::System::{
        LibraryLoader::{DONT_RESOLVE_DLL_REFERENCES, GetProcAddress, LoadLibraryA, LoadLibraryExW},
        Memory::{MEM_COMMIT, MEM_RESERVE, PAGE_EXECUTE_READWRITE, PAGE_READWRITE, VirtualAlloc, VirtualProtect},
    };

    /// `void (Line*, const char* text, const char* single, ..., const char* separators)`, separators at `[rsp+38h]`.
    type Split = unsafe extern "system" fn(*mut u8, *const u8, *const u8, usize, usize, usize, *const u8);
    const SPLIT: usize = 0x3c7_1690;
    const SIZE: usize = 0x2_1110;

    /// Fills in the import that the jump at `thunk` uses.
    unsafe fn import(base: usize, thunk: usize, name: &CStr) {
        // SAFETY: `jmp [rip+offset]` in a mapped copy of the game.
        unsafe {
            let code = ptr::read(base.wrapping_add(thunk) as *const [u8; 6]);
            assert_eq!(code[..2], [0xff, 0x25]);
            let offset = i32::from_le_bytes(code[2..].try_into().unwrap());
            let entry = base
                .wrapping_add(thunk)
                .wrapping_add(6)
                .strict_add_signed(offset as isize) as *mut usize;
            let module = LoadLibraryA(c"VCRUNTIME140.dll".as_ptr().cast());
            let function = GetProcAddress(module, name.as_ptr().cast()).unwrap() as usize;
            let mut old = 0;
            assert_ne!(VirtualProtect(entry.cast(), 8, PAGE_READWRITE, &raw mut old), 0);
            ptr::write(entry, function);
        }
    }

    /// What the game can read from a split line: the count and every slot as text.
    unsafe fn view(line: &[u8]) -> (i32, Vec<&CStr>) {
        let count = i32::from_le_bytes(line[..4].try_into().unwrap());
        let slots = line[4..4 + 34 * SLOT - 0xf00].chunks(SLOT);
        (
            count,
            slots.map(|slot| CStr::from_bytes_until_nul(slot).unwrap()).collect(),
        )
    }

    /// Import entries the splitter uses, and where they lead.
    const fn imports() -> [(usize, &'static CStr, &'static CStr); 3] {
        [
            (0x524_bf80, c"VCRUNTIME140.dll", c"memset"),
            (0x524_bf70, c"VCRUNTIME140.dll", c"memcpy"),
            (0x524_c7f8, c"ucrtbase.dll", c"strtok"),
        ]
    }

    /// The skip code, followed by the game's own loop.
    #[test]
    fn search_finds_the_first_match() {
        // `push rbx; push rdi; mov rax, rcx; mov ecx, edx; mov rdx, rax; mov ebx, r8d; xor edi, edi`
        let mut code = vec![
            0x53, 0x57, 0x48, 0x8b, 0xc1, 0x8b, 0xca, 0x48, 0x8b, 0xd0, 0x41, 0x8b, 0xd8, 0x33, 0xff,
        ];
        code.extend(SKIP);
        // The loop as in the game, but for an end that returns `edi`, or the length without a match.
        code.extend([0x8b, 0xc7, 0x39, 0x1c, 0x82, 0x74, 8, 0xff, 0xc7, 0x3b, 0xf9, 0x73, 2]);
        code.extend([0xeb, 0xf1, 0x8b, 0xc7, 0x5f, 0x5b, 0xc3]);
        // SAFETY: our own code in our own page, called with a list of the length given.
        unsafe {
            let page = VirtualAlloc(ptr::null(), 0x1000, MEM_COMMIT | MEM_RESERVE, PAGE_EXECUTE_READWRITE);
            ptr::copy_nonoverlapping(code.as_ptr(), page.cast(), code.len());
            let find = mem::transmute::<*mut c_void, unsafe extern "system" fn(*const u32, u32, u32) -> u32>(page);
            for length in 1..70_u32 {
                // Every value twice, so that only the first one counts.
                let list: Vec<u32> = (0..length).map(|index| index / 2 + 5).collect();
                for wanted in 0..length + 10 {
                    let first = list.iter().position(|&value| value == wanted);
                    let expected = first.map_or(length, |index| u32::try_from(index).unwrap());
                    assert_eq!(find(list.as_ptr(), length, wanted), expected, "{wanted} of {length}");
                }
            }
        }
    }

    /// The skip code, followed by a loop that compares the first 8 bytes instead of calling the game.
    #[test]
    fn text_search_finds_the_first_match() {
        type Find = unsafe extern "system" fn(*const [u32; 4], *const [u32; 4], *const [u32; 4]) -> *const [u32; 4];
        // `push rsi; push r15; push rbp; mov rsi, rcx; mov r15, rdx; lea rbp, [r8+31h]`
        let mut code = vec![
            0x56, 0x41, 0x57, 0x55, 0x48, 0x8b, 0xf1, 0x4c, 0x8b, 0xfa, 0x49, 0x8d, 0x68, 0x31,
        ];
        code.extend(TEXT_SKIP);
        // `next: mov rax, [r8]; cmp [rsi], rax; je done; add rsi, 10h; cmp rsi, r15; jne next; done: mov rax, rsi`
        code.extend([0x49, 0x8b, 0, 0x48, 0x39, 6, 0x74, 9, 0x48, 0x83, 0xc6, 0x10]);
        code.extend([
            0x49, 0x3b, 0xf7, 0x75, 0xef, 0x48, 0x8b, 0xc6, 0x5d, 0x41, 0x5f, 0x5e, 0xc3,
        ]);
        // SAFETY: our own code in our own page, called with a list and its end.
        unsafe {
            let page = VirtualAlloc(ptr::null(), 0x1000, MEM_COMMIT | MEM_RESERVE, PAGE_EXECUTE_READWRITE);
            ptr::copy_nonoverlapping(code.as_ptr(), page.cast(), code.len());
            let find = mem::transmute::<*mut c_void, Find>(page);
            for length in 1..40_u32 {
                // Entries with the same first number and another second one, and every entry twice. Other fields equal
                // the first number of other entries.
                let list: Vec<[u32; 4]> = (0..length).map(|i| [i / 4, i / 2 % 2, i / 4 + 1, i / 4 + 2]).collect();
                for wanted in
                    (0..length / 4 + 2).flat_map(|first| [[first, 0, 0, 0], [first, 1, 0, 0], [first, 2, 0, 0]])
                {
                    let expected = list.iter().position(|entry| entry[..2] == wanted[..2]);
                    let end = list.as_ptr_range().end;
                    let found = find(list.as_ptr(), end, &raw const wanted);
                    let expected = expected.map_or(end, |index| &raw const list[index]);
                    assert_eq!(found, expected, "{wanted:?} of {length}");
                }
            }
        }
    }

    /// Needs `BG3_COPY`, a copy of `bg3_dx11.exe`. The same results as the game's own search.
    #[test]
    #[ignore = "needs a copy of the game executable"]
    fn finds_text_like_the_game() {
        type Find = unsafe extern "system" fn(*mut *const Text, *const List, *const Text) -> *mut *const Text;
        let words: Vec<String> = [
            "",
            "a",
            "b",
            "ab",
            "abc",
            "fifteen letters",
            "fifteen letterz",
            "sixteen letters!",
        ]
        .into_iter()
        .chain(["sixteen letters?", "sixteen letters! and more", "a", "sixteen letters!"])
        .map(Into::into)
        .collect();
        let text = |word: &String| {
            let mut place = [0; 16];
            if word.len() < 16 {
                place[..word.len()].copy_from_slice(word.as_bytes());
            } else {
                place[..8].copy_from_slice(&(word.as_ptr() as usize).to_le_bytes());
            }
            let length = u32::try_from(word.len()).unwrap();
            let capacity = length.max(15);
            Text {
                place,
                length,
                capacity,
            }
        };
        let texts: Vec<Text> = words.iter().map(text).collect();
        // SAFETY: maps the file without running its start code; the search needs only `memcmp`.
        unsafe {
            let base = map();
            import(base, 0x4e6_7cd0, c"memcmp");
            let game: Find = mem::transmute(base + PLAIN_SEARCH.1);
            for length in 0..=words.len() {
                let first = if length == 0 { ptr::null() } else { texts.as_ptr() };
                let size = u32::try_from(length).unwrap();
                let list = List {
                    first,
                    capacity: size,
                    length: size,
                };
                for wanted in words.iter().chain([&"not there".into(), &"not there and long".into()]) {
                    let (mut expected, mut found) = (ptr::null(), ptr::null());
                    let text = text(wanted);
                    game(&raw mut expected, &raw const list, &raw const text);
                    find(&raw mut found, &raw const list, &raw const text);
                    assert_eq!(found, expected, "{wanted} of {length}");
                }
            }
        }
    }

    /// Maps the copy of the game without running its start code.
    unsafe fn map() -> usize {
        let path: Vec<u16> = env::var_os("BG3_COPY").unwrap().encode_wide().chain([0]).collect();
        // SAFETY: runs nothing; a mapped executable starts with its headers.
        unsafe {
            let base = LoadLibraryExW(path.as_ptr(), ptr::null_mut(), DONT_RESOLVE_DLL_REFERENCES) as usize;
            assert!(crate::image::supported(base));
            base
        }
    }

    /// Needs `BG3_COPY`, a copy of `bg3_dx11.exe`, and `BG3_LINES`, a file with lines from the game's stats files.
    /// Runs the game's own line splitter with and without the change.
    #[test]
    #[ignore = "needs a copy of the game executable and its stats files"]
    fn splits_every_line_the_same() {
        let text = fs::read(env::var_os("BG3_LINES").unwrap()).unwrap();
        let lines: Vec<Vec<u8>> = text
            .split(|&byte| byte == b'\n')
            .map(|line| [line.trim_ascii_end(), b"\0"].concat())
            .collect();
        assert!(lines.len() > 1000);
        // SAFETY: maps the file without running its start code. The splitter needs only the imports set here and
        // the static data of the file. The buffers have the size the game uses.
        unsafe {
            let base = map();
            for (entry, library, name) in imports() {
                let module = LoadLibraryA(library.as_ptr().cast());
                let function = GetProcAddress(module, name.as_ptr().cast()).unwrap() as usize;
                let entry = (base + entry) as *mut usize;
                let mut old = 0;
                assert_ne!(VirtualProtect(entry.cast(), 8, PAGE_READWRITE, &raw mut old), 0);
                ptr::write(entry, function);
            }
            let split: Split = mem::transmute(base + SPLIT);
            let run = |line: &[u8], single: &CStr, separators: *const u8, fill: u8| {
                let mut out = vec![fill; SIZE];
                split(
                    out.as_mut_ptr(),
                    line.as_ptr(),
                    single.as_ptr().cast(),
                    0,
                    0,
                    0,
                    separators,
                );
                out
            };
            let cases = [(c"", ptr::null()), (c",", c" ,\t".as_ptr().cast())];
            let time = || {
                let mut out = vec![0; SIZE];
                let started = Instant::now();
                for line in &lines {
                    split(out.as_mut_ptr(), line.as_ptr(), ptr::null(), 0, 0, 0, ptr::null());
                }
                hint::black_box(&out);
                started.elapsed()
            };
            let before: Vec<_> = cases
                .iter()
                .map(|(single, separators)| {
                    lines
                        .iter()
                        .map(|line| {
                            let out = run(line, single, *separators, 0xcc);
                            let (count, slots) = view(&out);
                            (count, blake3::hash(format!("{slots:?}").as_bytes()))
                        })
                        .collect::<Vec<_>>()
                })
                .collect();
            let old = time();
            install(base).unwrap();
            let new = time();
            let mut most = 0;
            for ((single, separators), before) in cases.iter().zip(before) {
                for (line, expected) in lines.iter().zip(before) {
                    let out = run(line, single, *separators, 0xcc);
                    let (count, slots) = view(&out);
                    most = most.max(count);
                    let actual = (count, blake3::hash(format!("{slots:?}").as_bytes()));
                    assert_eq!(actual, expected, "{:?}", String::from_utf8_lossy(line));
                }
            }
            println!(
                "{} lines, up to {most} parts: {old:?} before, {new:?} after",
                lines.len()
            );
        }
    }
}
