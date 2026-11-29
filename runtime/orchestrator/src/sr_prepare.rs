// SPDX-License-Identifier: MIT
//! An SR provider prepared away from the thread that renders.
//!
//! A vendor builds its pipelines when it first dispatches: FSR4 took 33 s on a cold driver cache,
//! and an engine whose game thread waits on its render thread (Unreal's 30 s render fence) exits
//! when that happens on the render thread. A preparation runs that work on a worker thread while
//! the active provider keeps serving frames, and the render thread collects the result at a frame
//! boundary of its choosing.
//!
//! Ownership of the result is decided under one lock. The render thread takes a finished result
//! and owns it from then on. A preparation dropped before it finishes is abandoned: the worker
//! drops its result itself when it gets there, on its own thread, so nothing is leaked, released
//! twice, or released while the render thread is in the middle of a frame.
//!
//! Log sinks are called only from the thread that drives the frames, so a worker never calls one.
//! While a worker runs a preparation, `defer` queues its lines, including those a vendor forwards
//! from inside the work, and the render thread passes them on with `lines`.
use crate::sync::lock;
use std::cell::RefCell;
use std::sync::{Arc, Mutex};

type Lines = Mutex<Vec<Vec<u8>>>;

/// Runs a preparation: on a new thread, or on the caller's when the device cannot be used from
/// another one.
pub(crate) type Spawn = fn(Box<dyn FnOnce() + Send>);

thread_local! {
    // The queue of the preparation this thread is running, if it is running one.
    static QUEUE: RefCell<Option<Arc<Lines>>> = const { RefCell::new(None) };
}

/// Queues `line` for the render thread when the calling thread is running a preparation. False on
/// any other thread, whose caller logs as it always has.
pub(crate) fn defer(line: &[u8]) -> bool {
    QUEUE.with_borrow(|queue| {
        queue
            .as_ref()
            .map(|queue| lock(queue).push(line.to_vec()))
            .is_some()
    })
}

struct Slot<T> {
    outcome: Option<T>,
    abandoned: bool,
}

pub(crate) struct Preparation<T: Send + 'static> {
    lines: Arc<Lines>,
    slot: Arc<Mutex<Slot<T>>>,
}

impl<T: Send + 'static> Preparation<T> {
    pub(crate) fn start(spawn: Spawn, work: impl FnOnce() -> T + Send + 'static) -> Self {
        let lines = Arc::new(Mutex::new(Vec::new()));
        let slot = Arc::new(Mutex::new(Slot {
            outcome: None,
            abandoned: false,
        }));
        let (queue, result) = (lines.clone(), slot.clone());
        spawn(Box::new(move || {
            let outer = QUEUE.replace(Some(queue));
            let outcome = work();
            let unclaimed = {
                let mut slot = lock(&result);
                if slot.abandoned {
                    Some(outcome)
                } else {
                    slot.outcome = Some(outcome);
                    None
                }
            };
            // Released outside the lock, and still under this preparation's queue.
            drop(unclaimed);
            QUEUE.set(outer);
        }));
        Self { lines, slot }
    }

    /// The lines logged since the last call, oldest first.
    pub(crate) fn lines(&self) -> Vec<Vec<u8>> {
        std::mem::take(&mut *lock(&self.lines))
    }

    /// Whether the work has finished and its result is waiting to be taken.
    pub(crate) fn finished(&self) -> bool {
        lock(&self.slot).outcome.is_some()
    }

    pub(crate) fn inspect<R>(&self, read: impl FnOnce(&T) -> R) -> Option<R> {
        lock(&self.slot).outcome.as_ref().map(read)
    }

    /// The result, waiting for the work to finish: for an owner whose device it may not outlive
    /// (a Vulkan device has no reference the worker could hold), at stop or a device change.
    pub(crate) fn wait(&self) -> T {
        loop {
            if let Some(outcome) = self.take() {
                return outcome;
            }
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
    }

    /// The result, once the work has finished; None while it runs.
    pub(crate) fn take(&self) -> Option<T> {
        lock(&self.slot).outcome.take()
    }
}

impl<T: Send + 'static> Drop for Preparation<T> {
    fn drop(&mut self) {
        let finished = {
            let mut slot = lock(&self.slot);
            slot.abandoned = true;
            slot.outcome.take()
        };
        drop(finished);
    }
}

/// Runs the work on the caller's thread.
pub(crate) fn inline(work: Box<dyn FnOnce() + Send>) {
    work();
}

/// Runs the work on a new thread. A thread that cannot be started leaves the work to the caller's
/// thread, which is what every preparation did before there was a worker.
pub(crate) fn thread(work: Box<dyn FnOnce() + Send>) {
    let shared = Arc::new(Mutex::new(Some(work)));
    let worker = shared.clone();
    let started = std::thread::Builder::new()
        .name("rsf-sr-prepare".into())
        .spawn(move || {
            if let Some(work) = lock(&worker).take() {
                work();
            }
        });
    if started.is_err()
        && let Some(work) = lock(&shared).take()
    {
        work();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    thread_local! {
        static HELD: RefCell<Vec<Box<dyn FnOnce() + Send>>> = const { RefCell::new(Vec::new()) };
    }

    fn hold(work: Box<dyn FnOnce() + Send>) {
        HELD.with_borrow_mut(|held| held.push(work));
    }

    fn run_held() {
        for work in HELD.take() {
            work();
        }
    }

    static DROPPED: Mutex<Vec<&'static str>> = Mutex::new(Vec::new());

    struct Tracked(&'static str);
    impl Drop for Tracked {
        fn drop(&mut self) {
            defer(b"released");
            lock(&DROPPED).push(self.0);
        }
    }

    fn dropped(name: &str) -> usize {
        lock(&DROPPED).iter().filter(|n| **n == name).count()
    }

    #[test]
    fn a_finished_result_is_taken_once_and_its_lines_are_queued() {
        let preparation = Preparation::start(hold, || {
            assert!(defer(b"building"));
            Tracked("taken")
        });
        assert!(preparation.take().is_none(), "held, not run");
        assert!(!defer(b"render thread"), "only a worker defers");
        run_held();
        assert_eq!(preparation.lines(), [b"building".to_vec()]);
        let outcome = preparation.take().expect("finished");
        assert!(preparation.take().is_none());
        drop(preparation);
        assert_eq!(dropped("taken"), 0, "the taker owns it");
        drop(outcome);
        assert_eq!(dropped("taken"), 1);
    }

    #[test]
    fn an_abandoned_preparation_is_released_once_by_whoever_holds_it() {
        // Abandoned while running: the worker releases it when it finishes.
        let running = Preparation::start(hold, || Tracked("running"));
        drop(running);
        assert_eq!(dropped("running"), 0);
        run_held();
        assert_eq!(dropped("running"), 1);

        // Abandoned after finishing: the dropping thread releases it.
        let finished = Preparation::start(inline, || Tracked("finished"));
        drop(finished);
        assert_eq!(dropped("finished"), 1);
        assert!(!defer(b"after"), "the queue ends with the work");
    }

    #[test]
    fn a_thread_runs_the_work_and_reports_through_the_slot() {
        let preparation = Preparation::start(thread, || {
            defer(b"on the worker");
            std::thread::current().name().map(str::to_owned)
        });
        let name = loop {
            if let Some(name) = preparation.take() {
                break name;
            }
            std::thread::yield_now();
        };
        assert_eq!(name.as_deref(), Some("rsf-sr-prepare"));
        assert_eq!(preparation.lines(), [b"on the worker".to_vec()]);
    }
}
