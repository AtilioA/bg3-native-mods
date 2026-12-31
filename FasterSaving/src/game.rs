//! The supported executables, and where they have the code that the mod uses.
//!
//! Other modules name an address once, with its place in `bg3_dx11.exe` 4.78.54.485. `tools/addresses.py` finds it in the
//! other executables and writes `addresses.rs`. No other module knows which executable runs.

use core::{
    ffi::c_void,
    ptr,
    sync::atomic::{AtomicUsize, Ordering},
};

use windows_sys::Win32::System::{Diagnostics::Debug::IMAGE_NT_HEADERS64, SystemServices::IMAGE_DOS_HEADER};

use crate::addresses::{ADDRESSES, BUILDS, COMPONENTS};

/// How many of `BUILDS` were used in the game. The others were only compared with them.
const TESTED: usize = 2;

/// Index in `BUILDS`.
static BUILD: AtomicUsize = AtomicUsize::new(0);

/// An address in each of `BUILDS`.
#[derive(Clone, Copy)]
pub(crate) struct Each(&'static [u32; BUILDS.len()]);

/// The address that is `key` in the first of `BUILDS`. Without a row for it, constants do not compile.
#[expect(
    clippy::indexing_slicing,
    clippy::arithmetic_side_effects,
    clippy::panic,
    reason = "runs in the compiler, for constants"
)]
pub(crate) const fn at(key: usize) -> Each {
    let mut row = 0;
    while row < ADDRESSES.len() {
        if ADDRESSES[row][0] as usize == key {
            return Each(&ADDRESSES[row]);
        }
        row += 1;
    }
    panic!("new address: run `python tools/addresses.py --write`")
}

impl Each {
    /// The address in the executable that `select` found.
    pub(crate) fn get(self) -> usize {
        self.0.get(BUILD.load(Ordering::Relaxed)).map_or(0, |&rva| rva as usize)
    }
}

/// The component ID of the serializer with this index.
pub(crate) fn component(index: usize) -> Option<Each> {
    COMPONENTS.get(index).map(Each)
}

/// A `call` and the function it calls.
#[derive(Clone, Copy)]
pub(crate) struct Call(Each, Each);

pub(crate) const fn call(key: usize, target: Each) -> Call {
    Call(at(key), target)
}

impl Call {
    pub(crate) fn get(self) -> (usize, usize) {
        (self.0.get(), self.1.get())
    }
}

/// Code of the game that contains addresses.
pub(crate) struct Code<const N: usize> {
    pub(crate) at: Each,
    /// The code with zeros for the addresses.
    pub(crate) bytes: [u8; N],
    /// Where the 4 bytes of an address are, and what it points at. They must end the instruction.
    pub(crate) operands: &'static [(usize, Each)],
}

impl<const N: usize> Code<N> {
    pub(crate) fn get(&self) -> [u8; N] {
        let mut bytes = self.bytes;
        for &(offset, target) in self.operands {
            let next = self.at.get().wrapping_add(offset).wrapping_add(4);
            // Both lie in one image, which is smaller than 2 GB.
            #[expect(clippy::cast_possible_truncation, reason = "the operand is the lower half")]
            let distance = target.get().wrapping_sub(next) as u32;
            if let Some(operand) = bytes.get_mut(offset..).and_then(<[u8]>::first_chunk_mut) {
                *operand = distance.to_le_bytes();
            }
        }
        bytes
    }
}

/// Finds out which executable is mapped at `base`, and returns its name. Must run before any hook does.
///
/// # Safety
/// `base` must be the base address of a mapped 64-bit Windows PE image.
pub(crate) unsafe fn select(base: usize) -> Result<String, String> {
    // SAFETY: inherited contract.
    let build = unsafe { build(base) };
    let known = BUILDS.iter().enumerate().find(|(_, (_, known))| build == Some(*known));
    let (index, (name, _)) = known.ok_or_else(|| format!("unknown game version {build:x?}, the mod stays off."))?;
    BUILD.store(index, Ordering::Relaxed);
    let note = if index < TESTED {
        ""
    } else {
        ", experimental: not tested in the game"
    };
    Ok(format!("{name}{note}"))
}

/// Reads `(TimeDateStamp, SizeOfImage)` from a mapped 64-bit PE image.
///
/// # Safety
/// `base` must be the base address of a mapped 64-bit Windows PE image.
pub(crate) unsafe fn build(base: usize) -> Option<(u32, u32)> {
    // SAFETY: mapped PE images begin with DOS and NT headers inside the image.
    unsafe {
        let base = base as *const c_void;
        let dos = ptr::read(base.cast::<IMAGE_DOS_HEADER>());
        let headers = base.byte_add(usize::try_from(dos.e_lfanew).ok()?);
        let nt = ptr::read_unaligned(headers.cast::<IMAGE_NT_HEADERS64>());
        Some((nt.FileHeader.TimeDateStamp, nt.OptionalHeader.SizeOfImage))
    }
}
