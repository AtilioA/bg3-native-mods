//! The black screen of fast travel. It stays until everything has loaded, then fades out quicker than the game would.
//!
//! The player cannot move before the game's own fade is over. The game starts to count down its length only after
//! everything has loaded, so this ends the countdown with the short fade, not before: the UI drops the black screen with
//! the game's fade. The UI of a fade takes all input too, and stops that when the short fade starts.

use std::sync::atomic::{AtomicU64, Ordering};

use crate::{
    Game, clock,
    patch::{self, Splice},
};

/// How long the game's own fade stays hidden after the trip.
const HIDDEN_MS: u64 = 2_000;

/// Offset from where the opacity reaches the UI to where the spinner does.
const SPINNER: usize = 0x38;
/// `movss xmm1, [r12-4]`: the new opacity.
const NEW_OPACITY: [u8; 7] = [0xf3, 0x41, 0x0f, 0x10, 0x4c, 0x24, 0xfc];
/// `movss xmm0, [rbx+0xa40]` and `movss xmm0, [rdi+0x788]`: the opacity in the UI, for everyone and for one player.
const OLD_OPACITY: [[u8; 8]; 2] = [
    [0xf3, 0x0f, 0x10, 0x83, 0x40, 0x0a, 0, 0],
    [0xf3, 0x0f, 0x10, 0x87, 0x88, 0x07, 0, 0],
];
/// `movzx eax, byte [r12]`: whether there is a spinner.
const HAS_SPINNER: [u8; 5] = [0x41, 0x0f, 0xb6, 0x04, 0x24];

/// `mov r8, rsi; lea rdx, [rsp+60h]; lea rcx, [rsp+70h]`, the start of the loop over all fades.
const LOOP: [u8; 13] = [
    0x4c, 0x8b, 0xc6, 0x48, 0x8d, 0x54, 0x24, 0x60, 0x48, 0x8d, 0x4c, 0x24, 0x70,
];

/// `movss xmm0, [rsi]; subss xmm0, xmm7`: the time left of a fade, less that of this step.
const COUNT: [u8; 8] = [0xf3, 0x0f, 0x10, 0x06, 0xf3, 0x0f, 0x5c, 0xc7];
/// `movsx r8, word [rbp+220h]; mov [rsp+40h], r8w`, before the last countdown.
const BEFORE_COUNT: [u8; 14] = [
    0x4c, 0x0f, 0xbf, 0x85, 0x20, 0x02, 0, 0, 0x66, 0x44, 0x89, 0x44, 0x24, 0x40,
];
/// Offsets from the two calls of the check to the countdowns: to black and while black, then back from it.
const COUNTS: [usize; 2] = [0xcd, 0x155];
const LAST_COUNT: usize = 0xb4;

/// Milliseconds.
static LENGTH: AtomicU64 = AtomicU64::new(0);
/// Offsets from where the opacity reaches the UI to where the block of the input does, for everyone and for one player.
const BLOCK: [usize; 2] = [0x92, 0x65];
/// `cmp byte [rbx+0xa88], 1; je next; mov byte [rbx+0xa88], 1`, and the same with `[rdi+0x7d0]`.
const SET_BLOCK: [&[u8]; 2] = [
    &[
        0x80, 0xbb, 0x88, 0x0a, 0, 0, 1, 0x0f, 0x84, 0x4e, 0x01, 0, 0, 0xc6, 0x83, 0x88, 0x0a, 0, 0, 1,
    ],
    &[
        0x80, 0xbf, 0xd0, 0x07, 0, 0, 1, 0x74, 0x21, 0xc6, 0x87, 0xd0, 0x07, 0, 0, 1,
    ],
];
/// The operand of both instructions.
const BLOCKED: [[u8; 5]; 2] = [[0x83, 0x88, 0x0a, 0, 0], [0x87, 0xd0, 0x07, 0, 0]];

/// `clock::now()` since when the destination shows, or 0 while it is covered.
static SHOWN: AtomicU64 = AtomicU64::new(0);

/// Called for each check of fast travel. `waits`: the trip goes on.
pub(crate) fn travel(waits: bool) {
    let now = clock::now();
    SHOWN.store(if waits { 0 } else { now }, Ordering::Relaxed);
}

/// How much of the short fade is left, from 1 to 0. `None` leaves the fade to the game.
fn left() -> Option<f32> {
    let shown = SHOWN.load(Ordering::Relaxed);
    let passed = clock::now().saturating_sub(shown);
    (shown != 0 && passed < HIDDEN_MS).then(|| part_left(passed, LENGTH.load(Ordering::Relaxed)))
}

fn part_left(passed: u64, length: u64) -> f32 {
    let of = |time| f32::from(u16::try_from(time).unwrap_or(u16::MAX));
    if passed < length {
        1.0 - of(passed) / of(length)
    } else {
        0.0
    }
}

extern "system" fn skips() -> bool {
    left() == Some(0.0)
}

/// The time left to black and while black.
extern "system" fn count(seconds: f32, passed: f32) -> f32 {
    if left().is_some() { 0.0 } else { seconds - passed }
}

/// The time left back from black.
extern "system" fn count_last(seconds: f32, passed: f32) -> f32 {
    if skips() { 0.0 } else { seconds - passed }
}

extern "system" fn blocks() -> bool {
    left().is_none()
}

extern "system" fn opacity(value: f32) -> f32 {
    left().map_or(value, |left| value.min(left))
}

extern "system" fn spinner(value: u32) -> u32 {
    if left().is_some() { 0 } else { value }
}

/// # Safety
/// `game` must be verified.
pub(crate) unsafe fn install(game: &Game) -> Result<(), patch::Error> {
    let Game { base, build, .. } = *game;
    LENGTH.store(game.config.fast_travel_fade_ms.unwrap_or(0).into(), Ordering::Relaxed);
    let sites = build.fades.map(|at| base.wrapping_add(at));
    let expected = OLD_OPACITY.map(|old| [&NEW_OPACITY[..], &old].concat());
    let mut places = Vec::new();
    for ((at, expected), old) in sites.into_iter().zip(&expected).zip(OLD_OPACITY) {
        let mut code = vec![0xf3, 0x41, 0x0f, 0x10, 0x44, 0x24, 0xfc]; // movss xmm0, [r12-4]
        patch::call(&mut code, opacity as *const () as usize);
        code.extend([0x0f, 0x28, 0xc8]); // movaps xmm1, xmm0
        code.extend(old);
        places.push(Splice { at, expected, code });
        let mut code = HAS_SPINNER.to_vec();
        code.extend([0x8b, 0xc8]); // mov ecx, eax
        patch::call(&mut code, spinner as *const () as usize);
        places.push(Splice {
            at: at.wrapping_add(SPINNER),
            expected: &HAS_SPINNER,
            code,
        });
    }
    let [at, next] = build.fade_loop.map(|at| base.wrapping_add(at));
    for (((site, offset), expected), blocked) in sites.into_iter().zip(BLOCK).zip(SET_BLOCK).zip(BLOCKED) {
        let mut code = Vec::new();
        patch::call(&mut code, blocks as *const () as usize);
        code.push(0x38); // cmp [blocked], al
        code.extend(blocked);
        code.extend([0x75, 0x0e]); // jne changed
        patch::jump(&mut code, next);
        code.push(0x88); // changed: mov [blocked], al
        code.extend(blocked);
        places.push(Splice {
            at: site.wrapping_add(offset),
            expected,
            code,
        });
    }
    let mut code = Vec::new();
    patch::call(&mut code, skips as *const () as usize);
    code.extend([0x84, 0xc0, 0x74, 0x0e]); // test al, al; jz shown
    patch::jump(&mut code, next);
    code.extend(LOOP); // shown:
    places.push(Splice {
        at,
        expected: &LOOP,
        code,
    });
    let [code, mut last_code] = [count as *const (), count_last as *const ()].map(|function| {
        let mut code = vec![0xf3, 0x0f, 0x10, 0x06, 0x0f, 0x28, 0xcf]; // movss xmm0, [rsi]; movaps xmm1, xmm7
        patch::call(&mut code, function as usize);
        code
    });
    let [first, second] = build.streaming.fast_travel.map(|at| base.wrapping_add(at));
    for offset in COUNTS {
        places.push(Splice {
            at: first.wrapping_add(offset),
            expected: &COUNT,
            code: code.clone(),
        });
    }
    last_code.extend(BEFORE_COUNT);
    let last = [&BEFORE_COUNT[..], &COUNT].concat();
    places.push(Splice {
        at: second.wrapping_add(LAST_COUNT),
        expected: &last,
        code: last_code,
    });
    // SAFETY: the new code leaves the same registers as the old one, except those a call may change. The game calls a
    // function right before or after, so it keeps nothing in them. A fade the loop passes over ends for the UI like one
    // that is over: the game takes back the block of the input (caller for the rest).
    unsafe { patch::splice(&places) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fades_out_once_the_destination_shows() {
        LENGTH.store(60_000, Ordering::Relaxed);
        travel(true);
        assert_eq!(
            (opacity(1.0), spinner(1), skips(), blocks()),
            (1.0, 1, false, true),
            "covered"
        );
        travel(false);
        assert!(opacity(1.0) > 0.9 && !skips() && !blocks(), "starts to fade");
        assert_eq!(
            (opacity(0.3), spinner(1)),
            (0.3, 0),
            "never darker than the game's fade"
        );
        assert_eq!(
            count_last(0.75, 0.25),
            0.5,
            "the game's fade goes on until the short one is over"
        );
        LENGTH.store(0, Ordering::Relaxed);
        assert_eq!((opacity(1.0), count_last(0.75, 0.25)), (0.0, 0.0), "over");
        travel(true);
        assert_eq!((opacity(1.0), skips()), (1.0, false), "the next trip is covered again");
        assert_eq!(count(0.75, 0.25), 0.5);
        assert_eq!(
            [0, 50, 200, 900].map(|passed| part_left(passed, 200)),
            [1.0, 0.75, 0.0, 0.0]
        );
    }
}
