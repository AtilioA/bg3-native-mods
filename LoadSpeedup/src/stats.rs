//! For every line of a stats file, and again for every pattern it compares the line with, the game clears 32 text
//! slots of 4 KB each and then fills a few of them. An empty first byte is all an unused slot needs.

use core::{ffi::c_void, slice};

use crate::patch::{self, Redirect, Splice};

/// Import thunk of `memset`, and the call in the line splitter that clears slots 1 to 31.
const MEMSET: usize = 0x4e6_7cca;
const CALL: usize = 0x3c7_16df;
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

/// # Safety
/// As [`install`].
pub(crate) unsafe fn install_search(base: usize) -> Result<(), patch::Error> {
    let mut code = SEARCH_START.to_vec();
    code.extend(SKIP);
    // SAFETY: runs the replaced instruction and changes only what the loop after it sets itself.
    unsafe {
        patch::splice(&[Splice {
            at: base.wrapping_add(SEARCH),
            expected: &SEARCH_START,
            code,
        }])
    }
}

/// # Safety
/// `base` must be the supported executable, and its code must not have started.
pub(crate) unsafe fn install(base: usize) -> Result<(), patch::Error> {
    // SAFETY: same signature (caller for the rest).
    unsafe {
        patch::redirect(&[Redirect {
            at: base.wrapping_add(CALL),
            expected: base.wrapping_add(MEMSET),
            replacement: clear as *const () as usize,
        }])
    }
}

/// `memset` for that one call: `value` is always 0.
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

    /// Needs `BG3_COPY`, a copy of `bg3_dx11.exe`, and `BG3_LINES`, a file with lines from the game's stats files.
    /// Runs the game's own line splitter with and without the change.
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

    #[test]
    #[ignore = "needs a copy of the game executable and its stats files"]
    fn splits_every_line_the_same() {
        let path: Vec<u16> = env::var_os("BG3_COPY").unwrap().encode_wide().chain([0]).collect();
        let text = fs::read(env::var_os("BG3_LINES").unwrap()).unwrap();
        let lines: Vec<Vec<u8>> = text
            .split(|&byte| byte == b'\n')
            .map(|line| [line.trim_ascii_end(), b"\0"].concat())
            .collect();
        assert!(lines.len() > 1000);
        // SAFETY: maps the file without running its start code. The splitter needs only the imports set here and
        // the static data of the file. The buffers have the size the game uses.
        unsafe {
            let base = LoadLibraryExW(path.as_ptr(), ptr::null_mut(), DONT_RESOLVE_DLL_REFERENCES) as usize;
            assert!(crate::image::supported(base));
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
