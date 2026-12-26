//! What the game is doing.

use core::ptr;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use crate::game::Build;

/// Offsets from the client to its state machine and state.
const CLIENT_MACHINE: usize = 0x90;
const CLIENT_STATE: usize = 0x08;

static CLIENT: AtomicUsize = AtomicUsize::new(0);
/// Whether the main menu was about to appear at least once.
pub(crate) static STARTED: AtomicBool = AtomicBool::new(false);

/// # Safety
/// `base` must be the executable matching `build`.
pub(crate) unsafe fn install(base: usize, build: &Build) {
    CLIENT.store(base.wrapping_add(build.client), Ordering::Relaxed);
}

/// The client's game state, 0 if there is none yet.
pub(crate) fn client_state() -> u32 {
    let at = CLIENT.load(Ordering::Relaxed);
    if at == 0 {
        return 0;
    }
    // SAFETY: the global of the supported build. The client and its state machine live until the game exits.
    unsafe {
        let client = ptr::read_volatile(at as *const usize);
        if client == 0 {
            return 0;
        }
        let machine = ptr::read_volatile(client.wrapping_add(CLIENT_MACHINE) as *const usize);
        if machine == 0 {
            return 0;
        }
        ptr::read_volatile(machine.wrapping_add(CLIENT_STATE) as *const u32)
    }
}

/// The client only waits: `Init`, `InitMenu`, `LoadModule`, network setup, Idle, `LoadMenu`, `SwapLevel`, the unload
/// steps, `PrepareRunning`, `StartLoading`, `StopLoading`, `StartServer`.
pub(crate) const fn client_waits(state: u32) -> bool {
    matches!(state, 1..=6 | 9 | 11 | 13..=15 | 17 | 22..=24)
}

/// As above, and `LoadLevel` and `LoadSession`, where the client waits for the server.
pub(crate) const fn server_works(state: u32) -> bool {
    client_waits(state) || matches!(state, 10 | 12)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn never_lifts_the_limit_in_the_menu_or_in_play() {
        // Menu, Paused, Running, Disconnect, Join, Save, Movie, Lobby.
        for state in [0, 7, 16, 18, 19, 20, 21, 25, 28] {
            assert!(!client_waits(state) && !server_works(state), "{state}");
        }
        assert!(server_works(12) && !client_waits(12));
    }
}
