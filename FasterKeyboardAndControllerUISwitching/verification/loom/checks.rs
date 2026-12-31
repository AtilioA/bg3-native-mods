//! Runs the hand-over of the DLL (`core/src/batch.rs`) in every order that two threads allow.
use loom::{sync, thread};
use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};

#[allow(dead_code, reason = "the UI thread of the DLL reads every field")]
#[rustfmt::skip] // The rustfmt.toml of the DLL applies to the shared module.
#[path = "../../core/src/batch.rs"]
mod batch;
use batch::{Batch, Job};

/// Loom has no `recv_timeout` and does not report a dropped sender, so an empty URI ends the worker here.
const STOP: &str = "";

fn job(uri: String) -> Job {
    Job { uri, bytes: Vec::new(), parse: true }
}

/// `cancel_after` counts the steps of the UI thread. Returns how many documents came back.
fn run_batch(cancel_after: usize) -> usize {
    let (mut batch, worker) = Batch::new(vec!["a".into()]);
    let parsed = std::sync::Arc::new(AtomicUsize::new(0));
    let count = parsed.clone();
    let thread = thread::spawn(move || {
        worker.run(
            |jobs| jobs.recv().ok().filter(|job| job.uri != STOP),
            |job| {
                count.fetch_add(1, SeqCst);
                let includes = if job.uri == "a" { vec!["b".into(), "a".into()] } else { Vec::new() };
                (Some(job.uri.clone()), includes)
            },
        );
    });
    let mut docs = Vec::new();
    let mut step = 0;
    // One pass is one frame of `prepare` in src/hooks.rs.
    while !batch.is_done() {
        if step == cancel_after {
            batch.cancel();
            assert!(batch.is_cancelled());
        }
        step += 1;
        while let Some(finished) = batch.receive() {
            docs.extend(finished.doc);
        }
        if let Some(uri) = batch.next_uri() {
            batch.submit(job(uri));
        }
        thread::yield_now();
    }
    batch.submit(job(STOP.into()));
    thread.join().unwrap();
    assert_eq!(docs.len(), parsed.load(SeqCst), "a document got lost");
    docs.len()
}

#[test]
fn a_whole_batch_parses_each_file_once() {
    loom::model(|| assert_eq!(run_batch(usize::MAX), 2));
}

#[test]
fn a_cancelled_batch_ends_and_returns_every_document() {
    for step in 0..3 {
        loom::model(move || assert!(run_batch(step) <= 2));
    }
}
