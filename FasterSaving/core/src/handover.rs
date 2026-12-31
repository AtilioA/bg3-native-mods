//! Hands one job at a time from the thread that saves to a worker, and the result back.

use crate::sync::{Condvar, Mutex, MutexGuard};
use std::{mem, sync::PoisonError, time::Duration};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Job {
    Idle,
    Queued,
    Running,
}

/// What the saving thread and the worker share.
pub struct State {
    /// The object to save. It stays reserved until `release`, also after a failure. Zero means free.
    pub owner: usize,
    /// The last job succeeded, and `buf` holds its result.
    pub ok: bool,
    /// The result. The worker takes it for each job, so its capacity is reused.
    pub buf: Vec<u8>,
    /// A worker takes the next job.
    pub worker: bool,
    job: Job,
}

impl State {
    /// No worker and no job.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            owner: 0,
            ok: false,
            buf: Vec::new(),
            worker: false,
            job: Job::Idle,
        }
    }
}

impl Default for State {
    fn default() -> Self {
        Self::new()
    }
}

/// The fields are public because Loom cannot create them in a `const fn`.
pub struct Handover {
    /// Guards the job and its result.
    pub state: Mutex<State>,
    /// Signals a new job, a finished job or the end of the worker.
    pub wake: Condvar,
}

impl Handover {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Accepts jobs from now on. `start` launches the worker and tells whether that worked.
    pub fn open(&self, start: impl FnOnce() -> bool) -> bool {
        self.lock().worker = true;
        let started = start();
        if !started {
            self.lock().worker = false;
        }
        started
    }

    /// Queues a job. False if no worker would take it or another caller owns it. Pair true with `release`.
    pub fn request(&self, owner: usize) -> bool {
        let mut state = self.lock();
        if owner == 0 || state.owner != 0 || !state.worker {
            return false;
        }
        state.owner = owner;
        state.job = Job::Queued;
        state.ok = false;
        self.wake.notify_all();
        true
    }

    /// Waits until the worker touches neither the object nor the buffer.
    pub fn join(&self) -> MutexGuard<'_, State> {
        let mut state = self.lock();
        while state.job != Job::Idle {
            state = self.wake.wait(state).unwrap_or_else(PoisonError::into_inner);
        }
        state
    }

    /// Ends the reservation of a successful `request`.
    pub fn release(&self) {
        let mut state = self.join();
        state.ok = false;
        state.owner = 0;
    }

    /// The worker's next job with an empty buffer. After `None` no further job is accepted, so the worker must end.
    ///
    /// `retired` is asked at least once per `poll` while there is no job.
    pub fn next(&self, poll: Duration, retired: impl Fn() -> bool) -> Option<(usize, Vec<u8>)> {
        let mut state = self.lock();
        while state.job != Job::Queued {
            if retired() {
                state.worker = false;
                state.buf = Vec::new();
                return None;
            }
            state = self
                .wake
                .wait_timeout(state, poll)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
        state.job = Job::Running;
        let mut buf = mem::take(&mut state.buf);
        buf.clear();
        Some((state.owner, buf))
    }

    /// Publishes the result of the job from `next`.
    pub fn finish(&self, buf: Vec<u8>, ok: bool) {
        let mut state = self.lock();
        state.buf = buf;
        state.ok = ok;
        state.job = Job::Idle;
        self.wake.notify_all();
    }
}
