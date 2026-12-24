//! Running slow work off the main thread, so the screen never waits for it.
//!
//! A [`Task`] runs a job in its own thread and keeps the last result. The UI only ever
//! *looks* at a task (never waits for it), so a job that hangs (a dead network share, a
//! D-Bus service that doesn't answer) costs one parked thread, not a frozen screen. A task
//! runs one job at a time: asking it to start while a job is still running does nothing,
//! so a hung job can't pile up threads either.

use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

/// What a task has done so far, shared between the UI and the worker thread.
struct Slot<T> {
    /// The last finished job's result, if any job has finished.
    value: Option<T>,
    /// When the last job finished.
    finished_at: Option<Instant>,
    /// When the job now running started; `None` while idle.
    running_since: Option<Instant>,
}

/// A background job and its latest result. Cloning a `Task` gives another handle to the
/// same job (the state lives behind an `Arc`).
pub struct Task<T> {
    /// The shared state. `Arc` lets the worker thread keep it alive; `Mutex` lets both
    /// sides update it safely. The lock is only held for a moment, never during the job.
    slot: Arc<Mutex<Slot<T>>>,
}

impl<T> Clone for Task<T> {
    fn clone(&self) -> Self {
        Task {
            slot: Arc::clone(&self.slot),
        }
    }
}

impl<T> Default for Task<T> {
    fn default() -> Self {
        Task {
            slot: Arc::new(Mutex::new(Slot {
                value: None,
                finished_at: None,
                running_since: None,
            })),
        }
    }
}

impl<T: Send + 'static> Task<T> {
    /// A task that hasn't run yet.
    pub fn new() -> Task<T> {
        Task::default()
    }

    /// Starts `job` in a new thread, unless a job is already running (then nothing happens
    /// and this returns `false`).
    pub fn start(&self, job: impl FnOnce() -> T + Send + 'static) -> bool {
        {
            let mut slot = lock(&self.slot);
            if slot.running_since.is_some() {
                return false;
            }
            slot.running_since = Some(Instant::now());
        }
        let shared = Arc::clone(&self.slot);
        let spawned = std::thread::Builder::new()
            .name("tuxforge-task".into())
            .spawn(move || {
                let value = job();
                let mut slot = lock(&shared);
                slot.value = Some(value);
                slot.finished_at = Some(Instant::now());
                slot.running_since = None;
            });
        if spawned.is_err() {
            // The system refused a new thread; mark the task idle so it can be retried.
            lock(&self.slot).running_since = None;
            return false;
        }
        true
    }

    /// How long the running job has been going, or `None` when no job is running.
    pub fn running_for(&self) -> Option<Duration> {
        lock(&self.slot).running_since.map(|t| t.elapsed())
    }

    /// How long ago the last job finished, or `None` if none has.
    pub fn age(&self) -> Option<Duration> {
        lock(&self.slot).finished_at.map(|t| t.elapsed())
    }

    /// Waits up to `limit` for the running job to finish, checking every few milliseconds.
    /// Used once at start-up so fast jobs (a local disk's free space) are ready for the very
    /// first frame; a slow job simply isn't ready yet when the limit runs out.
    pub fn wait_briefly(&self, limit: Duration) {
        let end = Instant::now() + limit;
        while self.running_for().is_some() && Instant::now() < end {
            std::thread::sleep(Duration::from_millis(2));
        }
    }
}

impl<T: Clone + Send + 'static> Task<T> {
    /// A copy of the last finished job's result, if there is one.
    pub fn value(&self) -> Option<T> {
        lock(&self.slot).value.clone()
    }
}

/// Locks the slot. If a worker thread panicked while holding the lock, the data is still
/// usable (it is only ever replaced whole), so the "poisoned" flag is ignored.
fn lock<T>(slot: &Mutex<Slot<T>>) -> MutexGuard<'_, Slot<T>> {
    slot.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;

    #[test]
    fn runs_a_job_and_keeps_its_result() {
        let task = Task::new();
        assert!(task.value().is_none());
        assert!(task.start(|| 42));
        task.wait_briefly(Duration::from_secs(2));
        assert_eq!(task.value(), Some(42));
        assert!(task.running_for().is_none());
        assert!(task.age().is_some());
    }

    #[test]
    fn a_running_job_blocks_a_second_start_but_not_the_caller() {
        let task: Task<u8> = Task::new();
        let (release, gate) = mpsc::channel::<()>();
        // A job that "hangs" until released.
        assert!(task.start(move || {
            let _ = gate.recv();
            1
        }));
        // The caller isn't blocked, and a second start is refused while the first runs.
        assert!(task.running_for().is_some());
        assert!(!task.start(|| 2));
        task.wait_briefly(Duration::from_millis(20));
        assert!(task.value().is_none(), "still hung");
        release.send(()).unwrap();
        task.wait_briefly(Duration::from_secs(2));
        assert_eq!(task.value(), Some(1));
    }
}
