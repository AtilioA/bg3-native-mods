//! Hands files from the UI thread to a worker and takes back what it made of them.
//!
//! The worker answers every job, also after a cancel, so that no document gets lost.

use std::collections::{BTreeSet, VecDeque};

use super::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
    mpsc::{Receiver, Sender, channel},
};

/// One file read on the UI thread, sent to the worker.
#[derive(Debug)]
pub struct Job {
    /// URI of the file.
    pub uri: String,
    /// What is in it.
    pub bytes: Vec<u8>,
    /// Whether to parse it, or only look for the files it includes.
    pub parse: bool,
}

/// What the worker made of one file.
#[derive(Debug)]
pub struct Finished<D> {
    /// URI of the file.
    pub uri: String,
    /// The parsed document.
    pub doc: Option<D>,
    /// Files it includes.
    discovered: Vec<String>,
}

/// UI-thread side. `D` is a parsed document that the receiver must keep or destroy.
#[derive(Debug)]
pub struct Batch<D> {
    queue: VecDeque<String>,
    visited: BTreeSet<String>,
    in_flight: usize,
    cancelled: Arc<AtomicBool>,
    jobs: Sender<Job>,
    results: Receiver<Finished<D>>,
}

/// The other side, for the worker thread.
#[derive(Debug)]
pub struct Worker<D> {
    cancelled: Arc<AtomicBool>,
    jobs: Receiver<Job>,
    results: Sender<Finished<D>>,
}

impl<D> Batch<D> {
    /// A batch that starts with the files `roots`.
    #[must_use]
    pub fn new(roots: Vec<String>) -> (Self, Worker<D>) {
        let (job_sender, jobs) = channel();
        let (result_sender, results) = channel();
        let cancelled = Arc::new(AtomicBool::new(false));
        let worker = Worker {
            cancelled: Arc::clone(&cancelled),
            jobs,
            results: result_sender,
        };
        let batch = Self {
            queue: roots.iter().cloned().collect(),
            visited: roots.into_iter().collect(),
            in_flight: 0,
            cancelled,
            jobs: job_sender,
            results,
        };
        (batch, worker)
    }

    /// The next file to read, if any.
    pub fn next_uri(&mut self) -> Option<String> {
        self.queue.pop_front()
    }

    /// Hands a file to the worker. Without a worker, the file is dropped.
    pub fn submit(&mut self, job: Job) {
        if self.jobs.send(job).is_ok() {
            self.in_flight = self.in_flight.saturating_add(1);
        }
    }

    /// Takes one result, if there is one, and queues the files it includes.
    pub fn receive(&mut self) -> Option<Finished<D>> {
        let finished = self.results.try_recv().ok()?;
        self.in_flight = self.in_flight.saturating_sub(1);
        if !self.is_cancelled() {
            for uri in &finished.discovered {
                if self.visited.insert(uri.clone()) {
                    self.queue.push_back(uri.clone());
                }
            }
        }
        Some(finished)
    }

    /// Asks the worker to stop. Results still come in and must be received until [`Self::is_done`].
    pub fn cancel(&mut self) {
        self.cancelled.store(true, Ordering::Relaxed);
        self.queue.clear();
    }

    /// Whether [`Self::cancel`] was called.
    #[must_use]
    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Relaxed)
    }

    /// Whether nothing is left to read or receive. Dropping the batch then ends its worker.
    #[must_use]
    pub fn is_done(&self) -> bool {
        self.queue.is_empty() && self.in_flight == 0
    }
}

impl<D> Worker<D> {
    /// Answers jobs until `next` has no more. `read` gives the document and the files it includes.
    pub fn run(self, next: impl Fn(&Receiver<Job>) -> Option<Job>, read: impl Fn(&Job) -> (Option<D>, Vec<String>)) {
        while let Some(job) = next(&self.jobs) {
            let (doc, discovered) = if self.cancelled.load(Ordering::Relaxed) {
                (None, Vec::new())
            } else {
                read(&job)
            };
            let answer = Finished {
                uri: job.uri,
                doc,
                discovered,
            };
            if self.results.send(answer).is_err() {
                return;
            }
        }
    }
}
