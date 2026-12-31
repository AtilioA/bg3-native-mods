//! Not in `shared.rs`, because Loom compiles that file with atomics that only work in its models.

use mod_core::shared::{SHORT, set_period};
use std::sync::atomic::{AtomicI64, Ordering};

#[test]
fn returns_to_the_normal_period() {
    let (period, normal) = (AtomicI64::new(33_333), AtomicI64::new(0));
    let tick = |lift| {
        set_period(&period, lift, &normal);
        period.load(Ordering::Relaxed)
    };
    assert_eq!(
        [false, true, true, false, false].map(tick),
        [33_333, SHORT, SHORT, 33_333, 33_333]
    );
    // Set by the game in between.
    assert_eq!(tick(true), SHORT);
    period.store(16_666, Ordering::Relaxed);
    assert_eq!([true, false].map(tick), [SHORT, 16_666]);
    period.store(0, Ordering::Relaxed);
    assert_eq!([true, false].map(tick), [0, 0], "the game's own \"no limit\" stays");
}

#[test]
fn leaves_an_unknown_short_period_alone() {
    let (period, normal) = (AtomicI64::new(SHORT), AtomicI64::new(0));
    set_period(&period, false, &normal);
    assert_eq!(period.load(Ordering::Relaxed), SHORT);
}
