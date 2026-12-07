//! Long-lived helper threads that process image bands alongside the caller.
//!
//! Starting a thread per frame is slow and, on ESP-IDF, unreliable (each exited
//! thread's memory is reclaimed later by the idle task; at viewfinder rates that
//! falls behind until thread creation fails). These threads start once and are
//! handed borrowed work, which they always finish before the caller continues.

use std::io;
use std::sync::mpsc::{self, Receiver, SendError, Sender};
use std::thread;

/// Stack for each helper (pipeline buffers live on the heap).
const STACK: usize = 8 * 1024;

type Job = Box<dyn FnOnce() + Send + 'static>;

struct Helper {
    jobs: Sender<Job>,
    done: Receiver<()>,
}

/// A fixed set of helper threads. With none, everything runs on the caller.
pub struct Helpers {
    threads: Vec<Helper>,
}

impl Helpers {
    /// Starts `count` helper threads (with whatever thread settings, e.g. CPU core,
    /// the platform applies to threads spawned from here).
    pub fn spawn(count: usize) -> io::Result<Self> {
        let threads = (0..count)
            .map(|i| {
                let (jobs, job_rx) = mpsc::channel::<Job>();
                let (done_tx, done) = mpsc::channel();
                thread::Builder::new()
                    .name(format!("pipeline{i}"))
                    .stack_size(STACK)
                    .spawn(move || {
                        for job in job_rx {
                            job();
                            if done_tx.send(()).is_err() {
                                return;
                            }
                        }
                    })?;
                Ok(Helper { jobs, done })
            })
            .collect::<io::Result<_>>()?;
        Ok(Self { threads })
    }

    /// No helpers: [`run`](Self::run) does all the work on the calling thread.
    pub fn none() -> Self {
        Self {
            threads: Vec::new(),
        }
    }

    /// Threads available to work at once, counting the caller.
    pub fn parallelism(&self) -> usize {
        self.threads.len() + 1
    }

    /// Runs `here` on the calling thread and each of `jobs` on a helper, at the same
    /// time, returning when all are finished. Jobs beyond the number of helpers (or
    /// whose helper has died) run on the calling thread.
    pub fn run<'a>(&self, jobs: Vec<Box<dyn FnOnce() + Send + 'a>>, here: impl FnOnce()) {
        // Waits for every started job when dropped, even if `here` panics, so no
        // job can outlive the borrows it was given.
        struct WaitAll<'h>(&'h [Helper]);
        impl Drop for WaitAll<'_> {
            fn drop(&mut self) {
                for helper in self.0 {
                    // An error means the helper died, so it's no longer running a job.
                    let _ = helper.done.recv();
                }
            }
        }

        let mut started = 0;
        let mut leftover = Vec::new();
        for job in jobs {
            let Some(helper) = self.threads.get(started) else {
                leftover.push(job);
                continue;
            };
            // SAFETY: only the lifetime is erased. `WaitAll` below blocks until this
            // job has run (or its helper has died) before `run` returns or unwinds,
            // so the job never outlives 'a.
            let job: Job =
                unsafe { std::mem::transmute::<Box<dyn FnOnce() + Send + 'a>, Job>(job) };
            match helper.jobs.send(job) {
                Ok(()) => started += 1,
                Err(SendError(job)) => leftover.push(job),
            }
        }
        let _wait = WaitAll(&self.threads[..started]);
        here();
        for job in leftover {
            job();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[test]
    fn runs_every_job_once_with_borrowed_data() {
        let counts: Vec<AtomicUsize> = (0..5).map(|_| AtomicUsize::new(0)).collect();
        for helpers in [
            Helpers::none(),
            Helpers::spawn(1).unwrap(),
            Helpers::spawn(3).unwrap(),
        ] {
            for round in 1..=3 {
                let jobs = counts[1..]
                    .iter()
                    .map(|c| {
                        Box::new(move || _ = c.fetch_add(1, Ordering::SeqCst))
                            as Box<dyn FnOnce() + Send>
                    })
                    .collect();
                helpers.run(jobs, || _ = counts[0].fetch_add(1, Ordering::SeqCst));
                assert!(counts.iter().all(|c| c.load(Ordering::SeqCst) == round));
            }
            counts.iter().for_each(|c| c.store(0, Ordering::SeqCst));
        }
    }
}
