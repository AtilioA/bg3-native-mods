//! Runs the DLL's own `core/src/shared.rs` with Loom's atomics, in every order that the memory model allows.
use loom::{sync, thread};
use sync::Arc;
use sync::atomic::{AtomicI32, AtomicI64, AtomicU64, Ordering};

#[rustfmt::skip] // The DLL's rustfmt.toml governs the shared module.
#[path = "../../core/src/shared.rs"]
mod shared;
use shared::*;

/// The game sets a new period while a loading screen starts and ends. It must be the one in use afterwards.
#[test]
fn a_new_period_of_the_game_is_never_lost() {
    loom::model(|| {
        let shared = Arc::new((AtomicI64::new(33_333), AtomicI64::new(0)));
        let game = {
            let shared = shared.clone();
            // Not `store`: Loom would order it before a compare-exchange that has already read the older value.
            thread::spawn(move || shared.0.swap(16_666, Ordering::Relaxed))
        };
        let (period, normal) = &*shared;
        for lift in [true, true, false] {
            set_period(period, lift, normal);
        }
        game.join().unwrap();
        set_period(period, false, normal);
        assert_eq!(period.load(Ordering::Relaxed), 16_666);
    });
}

/// Whoever sees a kept entry can use it: the user that keeps it alive is already counted, and only one is.
#[test]
fn a_kept_entry_has_its_own_user() {
    loom::model(|| {
        // Two threads of the game use the same entry.
        let shared = Arc::new((AtomicU64::new(0), AtomicI32::new(2)));
        let keepers = [(); 2].map(|()| {
            let shared = shared.clone();
            thread::spawn(move || {
                let kept = keep(&shared.0, 7, &shared.1);
                // The game's own release of this user.
                shared.1.fetch_sub(1, Ordering::AcqRel);
                kept
            })
        });
        if shared.0.load(Ordering::Acquire) == 7 {
            assert!(shared.1.load(Ordering::Relaxed) >= 1);
        }
        let kept = keepers.map(|keeper| keeper.join().unwrap());
        assert!(kept[0] != kept[1]);
        assert_eq!(shared.1.load(Ordering::Relaxed), 1);
    });
}

/// Closing twice at once must not count below zero, or the mod would never let go of the pak.
#[test]
fn closing_twice_leaves_no_user() {
    loom::model(|| {
        let users = Arc::new(Users::new(1));
        let other = {
            let users = users.clone();
            thread::spawn(move || users.remove())
        };
        users.remove();
        other.join().unwrap();
        assert!(!users.any());
        users.add();
        assert!(users.any());
    });
}

/// Two threads wait for different things. A wake-up that is lost or goes to the wrong one shows as a deadlock.
#[test]
fn every_waiting_thread_sees_its_change() {
    loom::model(|| {
        let shared = Arc::new((sync::Mutex::new([false; 2]), sync::Condvar::new()));
        let waiting = [0, 1].map(|n| {
            let shared = shared.clone();
            thread::spawn(move || {
                wait(&shared.0, &shared.1, |done| done[n]);
                assert!(lock(&shared.0)[n]);
            })
        });
        for n in [0, 1] {
            change(&shared.0, &shared.1, |done| done[n] = true);
        }
        for thread in waiting {
            thread.join().unwrap();
        }
    });
}
