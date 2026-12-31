//! Caches parsed Noesis XAML documents (`0x476bd80` output) so restored pages skip re-parsing XML.

use core::{ffi::c_void, ptr};

use crate::game::xaml_doc;

/// Heap storage for one Noesis `XamlParser` / document (`0x130` bytes, rounded to `0x140` at 16-byte alignment).
#[repr(C, align(16))]
pub struct DocStorage([u8; xaml_doc::STORAGE_SIZE]);

impl DocStorage {
    /// Zero-initialized heap storage ready for `parser_ctor`.
    #[must_use]
    pub fn allocate() -> ptr::NonNull<Self> {
        let boxed = Box::new(Self([0_u8; xaml_doc::STORAGE_SIZE]));
        // SAFETY: `Box::into_raw` is always non-null.
        unsafe { ptr::NonNull::new_unchecked(Box::into_raw(boxed)) }
    }

    /// Frees storage previously created by [`Self::allocate`] after its Noesis destructor has run.
    ///
    /// # Safety
    /// `ptr` must come from [`Self::allocate`], have no other owners, and have already been destructed.
    pub unsafe fn deallocate(ptr: ptr::NonNull<Self>) {
        // SAFETY: caller guarantees unique ownership from `allocate`.
        drop(unsafe { Box::from_raw(ptr.as_ptr()) });
    }
}

/// An owned parsed Noesis XAML document.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CachedDoc(ptr::NonNull<DocStorage>);

// SAFETY: one owner at a time; the game's allocator lets another thread free what a worker allocated.
unsafe impl Send for CachedDoc {}

impl CachedDoc {
    /// Wraps a constructed, parsed document storage pointer.
    #[must_use]
    pub const fn new(ptr: ptr::NonNull<DocStorage>) -> Self {
        Self(ptr)
    }

    /// Raw pointer to the Noesis `XamlParser` object.
    #[must_use]
    pub const fn as_ptr(self) -> *mut c_void {
        self.0.as_ptr().cast()
    }

    /// Underlying storage pointer for deallocation after `parser_dtor`.
    #[must_use]
    pub const fn storage(self) -> ptr::NonNull<DocStorage> {
        self.0
    }
}
