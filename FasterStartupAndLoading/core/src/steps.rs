//! The order in which the game loads its data. The start of `module.rs` in the DLL explains it.

/// Localization and sound.
pub const STEP_LOCALIZATION: i32 = 0;
/// Data banks.
pub const STEP_BANKS: i32 = 1;
/// Content, templates and stats.
pub const STEP_STATS: i32 = 2;
/// The first step that needs all of that.
pub const STEP_AFTER: i32 = 3;

/// Jobs queued and finished, since the game started: it can load a module more than once.
#[derive(Clone, Copy, Default)]
pub struct Jobs {
    /// Ever queued.
    pub queued: usize,
    /// Ever finished.
    pub done: usize,
}

impl Jobs {
    /// None yet.
    #[must_use]
    pub const fn new() -> Self {
        Self { queued: 0, done: 0 }
    }

    /// Whether none is left.
    #[must_use]
    pub const fn all_done(self) -> bool {
        self.done >= self.queued
    }
}

/// What has run so far.
#[derive(Default)]
pub struct Progress {
    /// The job for localization.
    pub localization: Jobs,
    /// The job for sound.
    pub sound: Jobs,
    /// Jobs for data banks.
    pub banks: Jobs,
    /// Those of them for the slow banks.
    pub slow: Jobs,
    /// Banks to load, the next one last.
    pub waiting: Vec<usize>,
    /// `done` counts the times the tags were loaded.
    pub tags: Jobs,
    /// Content and templates.
    pub other: Jobs,
    /// `done` counts started ones.
    pub stats: Jobs,
    /// How many of the three jobs of step 2 a worker has taken.
    pub taken: usize,
    /// Voices read early and not asked for yet.
    pub voices: bool,
    /// The same for icon atlases.
    pub atlases: bool,
    /// Where the game is between the two swapped steps: 0 outside, 1 in the later one, 2 in the earlier one.
    pub order: usize,
}

impl Progress {
    /// Before the first step.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            localization: Jobs::new(),
            sound: Jobs::new(),
            banks: Jobs::new(),
            slow: Jobs::new(),
            waiting: Vec::new(),
            tags: Jobs::new(),
            other: Jobs::new(),
            stats: Jobs::new(),
            taken: 0,
            voices: false,
            atlases: false,
            order: 0,
        }
    }

    /// Whether all banks but the slow ones are loaded.
    #[must_use]
    pub const fn formula_banks_done(&self) -> bool {
        self.banks.done.wrapping_sub(self.slow.done) >= self.banks.queued.wrapping_sub(self.slow.queued)
    }

    /// The step to run now instead of `step`, or `None` to wait. `jobs`: how many are not done yet.
    ///
    /// Each step sets the next number when it starts, so what follows the two swapped steps is corrected here as well.
    pub fn next(&mut self, step: i32, jobs: u32) -> Option<i32> {
        match (self.order, step) {
            (0, STEP_BANKS) => {
                self.order = 1;
                self.other.queued = self.other.queued.wrapping_add(2);
                self.stats.queued = self.stats.queued.wrapping_add(1);
                self.taken = 0;
                self.tags.queued = self.tags.queued.wrapping_add(1);
                Some(STEP_STATS)
            }
            (1, STEP_AFTER) if self.taken >= 3 && self.sound.all_done() => {
                self.order = 2;
                Some(STEP_BANKS)
            }
            (2, STEP_STATS) if jobs == 0 => {
                self.order = 0;
                Some(STEP_AFTER)
            }
            (0, _) if jobs == 0 => {
                if step == STEP_LOCALIZATION {
                    self.localization.queued = self.localization.queued.wrapping_add(1);
                    self.sound.queued = self.sound.queued.wrapping_add(1);
                }
                Some(step)
            }
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn runs_every_step_once() {
        let mut progress = Progress::new();
        for round in 1..3 {
            let (mut step, mut ran) = (0, Vec::new());
            while step < 6 {
                // Steps after the swapped ones have to wait for all jobs, and the banks for the jobs of step 2.
                if matches!(ran.len(), 3..) || ran.is_empty() {
                    assert_eq!(progress.next(step, 1), None, "{ran:?}");
                }
                if ran.len() == 2 {
                    assert_eq!(progress.next(step, 0), None, "banks before step 2");
                    progress.taken = 3;
                    assert_eq!(progress.next(step, 0), None, "banks before sound");
                    progress.sound.done = round;
                }
                let jobs = u32::from(matches!(ran.len(), 1 | 2));
                let now = progress.next(step, jobs).unwrap();
                ran.push(now);
                step = now + 1; // what the game does
            }
            assert_eq!(ran, [0, 2, 1, 3, 4, 5]);
            assert_eq!(
                [
                    progress.localization.queued,
                    progress.sound.queued,
                    progress.stats.queued
                ],
                [round; 3]
            );
        }
    }
}
