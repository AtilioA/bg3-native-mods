//! Every interleaving of the threads that share a save, on the source files of the DLL.
//!
//! Loom replaces the lock and condition variable. Its `wait_timeout` never times out, so tests wake idle workers.
#![allow(dead_code, clippy::new_without_default, reason = "the DLL uses the rest")]

use loom::{cell::UnsafeCell, sync, thread};
use std::time::Duration;
use sync::atomic::{AtomicBool, AtomicUsize, Ordering::Relaxed};
use sync::{Arc, Condvar, Mutex};

#[rustfmt::skip] // The rustfmt.toml of the DLL governs both files.
#[path = "../../core/src/handover.rs"]
mod handover;
#[rustfmt::skip]
#[path = "../../core/src/repack_queue.rs"]
mod repack_queue;

use handover::Handover;
use repack_queue::Queue;

/// The story that the worker reads and the game changes, and the switch that retires the worker.
struct Story {
    work: Handover,
    story: UnsafeCell<u8>,
    retired: AtomicBool,
}

impl Story {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            work: Handover { state: Mutex::new(handover::State::new()), wake: Condvar::new() },
            story: UnsafeCell::new(1),
            retired: AtomicBool::new(false),
        })
    }

    fn open(this: &Arc<Self>) -> thread::JoinHandle<()> {
        let mut handle = None;
        assert!(this.work.open(|| {
            let shared = this.clone();
            handle = Some(thread::spawn(move || {
                while let Some((owner, mut buf)) = shared.work.next(Duration::MAX, || shared.retired.load(Relaxed)) {
                    assert!(owner != 0 && buf.is_empty());
                    // SAFETY: Loom fails if the game changes the story during this read.
                    buf.push(shared.story.with(|story| unsafe { *story }));
                    shared.work.finish(buf, true);
                }
            }));
            true
        }));
        handle.unwrap()
    }

    fn retire(&self) {
        self.retired.store(true, Relaxed);
        drop(self.work.state.lock().unwrap());
        self.work.wake.notify_all();
    }
}

#[test]
fn story_is_complete_after_join_and_free_after_release() {
    loom::model(|| {
        let shared = Story::new();
        let worker = Story::open(&shared);
        for save in 1..=2 {
            assert!(shared.work.request(7));
            {
                let state = shared.work.join();
                assert!(state.ok && state.buf == [save]);
            }
            shared.work.release();
            // SAFETY: Loom fails if the worker still reads the story after `release`.
            shared.story.with_mut(|story| unsafe { *story += 1 });
        }
        shared.retire();
        worker.join().unwrap();
    });
}

/// A save must not wait for a worker that a reload has ended.
#[test]
fn request_races_with_retirement() {
    loom::model(|| {
        let shared = Story::new();
        // The worker ends at the first moment without a job, which can be before, during or after the request.
        shared.retired.store(true, Relaxed);
        let worker = Story::open(&shared);
        if shared.work.request(7) {
            assert!(shared.work.join().ok);
            shared.work.release();
        }
        worker.join().unwrap();
        assert!(!shared.work.request(7));
    });
}

#[test]
fn only_one_caller_owns_the_worker() {
    loom::model(|| {
        let shared = Story::new();
        let worker = Story::open(&shared);
        let owners = Arc::new(AtomicUsize::new(0));
        let save = |shared: &Story, owners: &AtomicUsize, owner| {
            if shared.work.request(owner) {
                assert_eq!(owners.fetch_add(1, Relaxed), 0);
                assert_eq!(shared.work.join().owner, owner);
                owners.fetch_sub(1, Relaxed);
                shared.work.release();
            }
        };
        let other = {
            let (shared, owners) = (shared.clone(), owners.clone());
            thread::spawn(move || save(&shared, &owners, 1))
        };
        save(&shared, &owners, 2);
        other.join().unwrap();
        shared.retire();
        worker.join().unwrap();
    });
}

/// The queue and a save file. The number in the file tells which save wrote it last.
struct Disk {
    queue: Queue<()>,
    file: UnsafeCell<u64>,
    done: AtomicUsize,
}

impl Disk {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            queue: Queue { state: Mutex::new(repack_queue::State::new()), wake: Condvar::new() },
            file: UnsafeCell::new(0),
            done: AtomicUsize::new(0),
        })
    }

    /// Repacks until the queue is empty, like the thread in repack.rs.
    fn work(&self) {
        while let Some((generation, ())) = self.queue.next(|()| Duration::ZERO) {
            // SAFETY: Loom fails if a save writes the file during the rename.
            let replace = || self.file.with_mut(|file| assert_eq!(unsafe { *file }, generation));
            self.queue.commit(generation, replace);
            self.done.fetch_add(1, Relaxed);
        }
    }

    /// A save: cancels, writes the file, then schedules a repack. Returns the worker it had to start.
    fn save(this: &Arc<Self>) -> Option<thread::JoinHandle<()>> {
        let generation = this.queue.cancel();
        // SAFETY: Loom fails if an older repack replaces the file after `cancel`.
        this.file.with_mut(|file| unsafe { *file = generation });
        let mut worker = None;
        this.queue.schedule(generation, (), || {
            let disk = this.clone();
            worker = Some(thread::spawn(move || disk.work()));
            true
        });
        worker
    }
}

#[test]
fn repack_never_replaces_a_newer_save_and_the_last_one_always_runs() {
    loom::model(|| {
        let disk = Disk::new();
        let workers = [Disk::save(&disk), Disk::save(&disk)];
        for worker in workers.into_iter().flatten() {
            worker.join().unwrap();
        }
        assert!(matches!(disk.done.load(Relaxed), 1 | 2));
        assert!(disk.queue.next(|()| Duration::ZERO).is_none());
    });
}

#[test]
fn stale_schedule_is_ignored() {
    loom::model(|| {
        let disk = Disk::new();
        let old = disk.queue.cancel();
        disk.queue.cancel();
        disk.queue.schedule(old, (), || unreachable!());
        assert!(disk.queue.cancelled(old));
        assert!(disk.queue.commit(old, || unreachable!()).is_none());
    });
}
