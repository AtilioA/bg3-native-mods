//! One pending repack. A new save cancels it, up to the moment the finished file is replaced.

use crate::sync::{Condvar, Mutex, MutexGuard};
use std::{sync::PoisonError, time::Duration};

/// The queue behind its lock.
pub struct State<T> {
    generation: u64,
    pending: Option<(u64, T)>,
    running: bool,
}

impl<T> State<T> {
    /// Nothing pending and no worker.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            generation: 0,
            pending: None,
            running: false,
        }
    }
}

impl<T> Default for State<T> {
    fn default() -> Self {
        Self::new()
    }
}

/// The fields are public because Loom cannot create them in a `const fn`.
pub struct Queue<T> {
    /// Guards the generation, the pending task and the worker flag.
    pub state: Mutex<State<T>>,
    /// Signals a changed pending task.
    pub wake: Condvar,
}

impl<T> Queue<T> {
    fn lock(&self) -> MutexGuard<'_, State<T>> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Invalidates the pending task and the running one. Returns the generation of the new save.
    pub fn cancel(&self) -> u64 {
        let mut state = self.lock();
        state.generation = state.generation.wrapping_add(1);
        state.pending = None;
        self.wake.notify_one();
        state.generation
    }

    /// A newer save started after `generation`.
    pub fn cancelled(&self, generation: u64) -> bool {
        self.lock().generation != generation
    }

    /// Replaces the pending task unless a newer save started. `start` launches a worker if none runs.
    pub fn schedule(&self, generation: u64, task: T, start: impl FnOnce() -> bool) {
        let mut state = self.lock();
        if generation != state.generation {
            return;
        }
        state.pending = Some((generation, task));
        if state.running {
            self.wake.notify_one();
        } else if start() {
            state.running = true;
        } else {
            state.pending = None;
        }
    }

    /// The worker's next task, once `delay` of it is zero. After `None` the worker must end.
    pub fn next(&self, delay: impl Fn(&T) -> Duration) -> Option<(u64, T)> {
        let mut state = self.lock();
        loop {
            let Some((_, task)) = &state.pending else {
                // Check for work and retire under the same lock that `schedule` uses.
                state.running = false;
                return None;
            };
            let delay = delay(task);
            if delay.is_zero() {
                return state.pending.take();
            }
            state = self
                .wake
                .wait_timeout(state, delay)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
    }

    /// Runs `replace` unless a newer save started. `cancel` waits for it, so keep it short.
    pub fn commit<R>(&self, generation: u64, replace: impl FnOnce() -> R) -> Option<R> {
        let state = self.lock();
        (state.generation == generation).then(replace)
    }
}
