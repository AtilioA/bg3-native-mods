//! A clock for code that asks for the time millions of times. Mods that change the game's speed hook the functions of
//! Windows, which makes each call slow, so this reads what `GetTickCount64` reads.

/// Milliseconds since Windows started, in steps of about 16.
#[cfg(not(miri))]
pub(crate) fn now() -> u64 {
    use core::ptr;
    /// `KUSER_SHARED_DATA`, at the same address in every process.
    const SHARED: usize = 0x7ffe_0000;
    /// `u32 TickCountMultiplier` and `u64 TickCountQuad` in it.
    const MULTIPLIER: usize = SHARED + 0x4;
    const TICKS: usize = SHARED + 0x320;

    // SAFETY: always mapped and readable; both fields are aligned.
    let (ticks, multiplier) = unsafe {
        (
            ptr::read_volatile(TICKS as *const u64),
            ptr::read_volatile(MULTIPLIER as *const u32),
        )
    };
    ticks.wrapping_mul(u64::from(multiplier)) >> 24
}

/// Miri knows neither fixed addresses nor `GetTickCount64`.
#[cfg(miri)]
pub(crate) fn now() -> u64 {
    static START: std::sync::LazyLock<std::time::Instant> = std::sync::LazyLock::new(std::time::Instant::now);
    u64::try_from(START.elapsed().as_millis()).unwrap_or(0).wrapping_add(1)
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows_sys::Win32::System::SystemInformation::GetTickCount64;

    #[test]
    fn agrees_with_windows() {
        for _ in 0..1000 {
            // SAFETY: only reads the time.
            let (before, ours, after) = unsafe { (GetTickCount64(), now(), GetTickCount64()) };
            assert!((before..=after).contains(&ours), "{before} {ours} {after}");
        }
    }
}
