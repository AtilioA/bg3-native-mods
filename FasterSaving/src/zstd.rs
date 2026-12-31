//! Fixed-parameter Zstd contexts. Foreground and repack workers never share a context.

use crate::log;
use core::{ffi::CStr, ptr::NonNull};
use zstd_sys::{
    ZSTD_CCtx, ZSTD_CCtx_reset, ZSTD_CCtx_setParameter, ZSTD_CCtx_setPledgedSrcSize,
    ZSTD_EndDirective::{ZSTD_e_continue, ZSTD_e_end},
    ZSTD_ResetDirective::ZSTD_reset_session_only,
    ZSTD_cParameter::{
        self, ZSTD_c_chainLog, ZSTD_c_compressionLevel, ZSTD_c_hashLog, ZSTD_c_jobSize, ZSTD_c_nbWorkers,
        ZSTD_c_searchLog, ZSTD_c_windowLog,
    },
    ZSTD_compress2, ZSTD_compressStream2, ZSTD_createCCtx, ZSTD_freeCCtx, ZSTD_getErrorName, ZSTD_inBuffer,
    ZSTD_isError, ZSTD_outBuffer,
};

pub(crate) struct Context(NonNull<ZSTD_CCtx>);

// SAFETY: ownership can move between threads; all operations require exclusive access.
unsafe impl Send for Context {}

impl Drop for Context {
    fn drop(&mut self) {
        // SAFETY: the context owns this allocation and waits for pending jobs on destruction.
        unsafe { ZSTD_freeCCtx(self.0.as_ptr()) };
    }
}

fn check(code: usize, operation: &str) -> Option<usize> {
    // SAFETY: libzstd accepts any status code and returns a static error string.
    unsafe {
        if ZSTD_isError(code) == 0 {
            return Some(code);
        }
        let error = CStr::from_ptr(ZSTD_getErrorName(code));
        log::line(format_args!("zstd: {operation}: {error:?}"));
    }
    None
}

impl Context {
    /// Encoder for a new save.
    pub(crate) fn new(level: i32, workers: i32) -> Option<Self> {
        Self::with(&[
            (ZSTD_c_compressionLevel, level),
            (ZSTD_c_windowLog, 22),
            (ZSTD_c_nbWorkers, workers),
            (ZSTD_c_jobSize, if workers > 0 { 2 << 20 } else { 0 }),
        ])
    }

    /// Single-threaded encoder for the smallest finished save.
    pub(crate) fn repack(level: i32) -> Option<Self> {
        let mut params = vec![(ZSTD_c_compressionLevel, level), (ZSTD_c_windowLog, 26)];
        if level >= 20 {
            params.extend([
                (ZSTD_c_searchLog, if level == 22 { 6 } else { 5 }),
                (ZSTD_c_chainLog, 26),
                (ZSTD_c_hashLog, 22),
            ]);
        }
        Self::with(&params)
    }

    fn with(params: &[(ZSTD_cParameter, i32)]) -> Option<Self> {
        // SAFETY: immediately transfer the new allocation to the owning context.
        let ctx = Self(NonNull::new(unsafe { ZSTD_createCCtx() })?);
        for &(param, value) in params {
            // SAFETY: parameter changes happen only at creation, before any compression.
            let result = unsafe { ZSTD_CCtx_setParameter(ctx.0.as_ptr(), param, value) };
            check(result, &format!("{param:?}={value}"))?;
        }
        Some(ctx)
    }

    pub(crate) fn compress(&mut self, src: &[u8], dst: &mut [u8]) -> Option<usize> {
        // SAFETY: exclusively owned context and separate buffers valid for the passed lengths.
        unsafe {
            check(ZSTD_CCtx_reset(self.0.as_ptr(), ZSTD_reset_session_only), "reset")?;
            check(
                ZSTD_compress2(
                    self.0.as_ptr(),
                    dst.as_mut_ptr().cast(),
                    dst.len(),
                    src.as_ptr().cast(),
                    src.len(),
                ),
                "compress",
            )
        }
    }

    pub(crate) fn stream(&mut self, src: &[u8], dst: &mut [u8], cancelled: impl Fn() -> bool) -> Option<usize> {
        let ctx = self.0.as_ptr();
        let mut output = ZSTD_outBuffer {
            dst: dst.as_mut_ptr().cast(),
            size: dst.len(),
            pos: 0,
        };
        let mut input = ZSTD_inBuffer {
            src: src.as_ptr().cast(),
            size: 0,
            pos: 0,
        };
        // SAFETY: exclusive context, fixed source size, and bounded, non-overlapping buffers.
        unsafe {
            check(ZSTD_CCtx_reset(ctx, ZSTD_reset_session_only), "reset")?;
            check(ZSTD_CCtx_setPledgedSrcSize(ctx, src.len() as u64), "pledged size")?;
            while !cancelled() && output.pos < output.size {
                // Never start with e_end: that can turn into one blocking compress2 call.
                let done = input.pos == src.len();
                input.size = input.pos.saturating_add(128 * 1024).min(src.len());
                let op = if done { ZSTD_e_end } else { ZSTD_e_continue };
                let remaining = check(ZSTD_compressStream2(ctx, &raw mut output, &raw mut input, op), "stream")?;
                if done && remaining == 0 {
                    return Some(output.pos);
                }
            }
        }
        None
    }
}
