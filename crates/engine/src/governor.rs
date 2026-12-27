//! One place decides how much CPU, memory and disk bandwidth all jobs share.
use diskara_platform::{Conditions, Medium, conditions};
use std::{
    sync::{
        Arc, Condvar, Mutex, MutexGuard, PoisonError,
        atomic::{AtomicBool, AtomicU8, AtomicU64, AtomicUsize, Ordering::Relaxed},
    },
    time::{Duration, Instant},
};

/// A panicking worker never leaves the counters guarded here inconsistent.
pub(crate) fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Limits {
    /// Share of logical processors that jobs may occupy, 5 to 100.
    pub cpu_percent: u32,
    /// Index memory for all volumes together.
    pub memory: u64,
    /// File content bytes per second. Zero means unlimited.
    pub io_per_second: u64,
    /// Reduce work on battery power.
    pub respect_battery: bool,
}
impl Default for Limits {
    fn default() -> Self {
        Self {
            cpu_percent: 50,
            memory: 2 << 30,
            io_per_second: 0,
            respect_battery: true,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Priority {
    /// The user waits for this result.
    User,
    /// Yields to user work and runs with low CPU and I/O priority.
    Background,
}

struct Bucket {
    available: f64,
    updated: Instant,
}
struct Sampled {
    conditions: Conditions,
    at: Option<Instant>,
}
pub struct Governor {
    limits: Mutex<Limits>,
    active: Mutex<usize>,
    released: Condvar,
    users: AtomicUsize,
    bucket: Mutex<Bucket>,
    sampled: Mutex<Sampled>,
    processors: usize,
}
impl Default for Governor {
    fn default() -> Self {
        Self::new(Limits::default())
    }
}

/// Permission to run one unit of work.
pub struct Slot<'a> {
    governor: &'a Governor,
    user: bool,
}
impl Drop for Slot<'_> {
    fn drop(&mut self) {
        *lock(&self.governor.active) -= 1;
        if self.user {
            self.governor.users.fetch_sub(1, Relaxed);
        }
        self.governor.released.notify_all();
    }
}

impl Governor {
    pub fn new(limits: Limits) -> Self {
        let processors = std::thread::available_parallelism().map_or(1, usize::from);
        Self::with_processors(limits, processors)
    }
    /// The CPU share applies to this number of processors. With one, the
    /// capacity is always one.
    pub fn with_processors(limits: Limits, processors: usize) -> Self {
        Self {
            limits: Mutex::new(limits),
            active: Mutex::new(0),
            released: Condvar::new(),
            users: AtomicUsize::new(0),
            bucket: Mutex::new(Bucket {
                available: 0.,
                updated: Instant::now(),
            }),
            sampled: Mutex::new(Sampled {
                conditions: Conditions::default(),
                at: None,
            }),
            processors,
        }
    }
    pub fn limits(&self) -> Limits {
        *lock(&self.limits)
    }
    pub fn set_limits(&self, limits: Limits) {
        *lock(&self.limits) = limits;
        self.released.notify_all();
    }
    /// Power and memory state, refreshed at most every two seconds.
    pub fn conditions(&self) -> Conditions {
        let mut s = lock(&self.sampled);
        if s.at.is_none_or(|t| t.elapsed() > Duration::from_secs(2)) {
            s.conditions = conditions();
            s.at = Some(Instant::now());
        }
        s.conditions
    }
    pub fn low_memory(&self) -> bool {
        let c = self.conditions();
        c.memory_total > 0 && c.memory_available < (c.memory_total / 16).min(1 << 30)
    }
    /// Units of work that may run at once, over all jobs.
    pub fn capacity(&self) -> usize {
        let l = self.limits();
        let c = self.conditions();
        let budget = (self.processors * l.cpu_percent.clamp(5, 100) as usize / 100).max(1);
        if self.low_memory() || (l.respect_battery && c.battery_saver) {
            1
        } else if l.respect_battery && c.on_battery {
            budget.div_ceil(2)
        } else {
            budget
        }
    }
    /// Threads worth starting for metadata or content reads on a device.
    pub fn workers(&self, medium: Medium) -> usize {
        let device = match medium {
            // Parallel readers only add seeks.
            Medium::Rotational => 1,
            Medium::Unknown => 4,
            Medium::Solid => 8,
            Medium::Nvme => 16,
        };
        self.capacity().min(device)
    }
    /// Block until a unit of work may start. Background work also waits for
    /// user work, but never longer than a moment, so it cannot starve.
    pub fn enter(&self, priority: Priority) -> Slot<'_> {
        let user = priority == Priority::User;
        if user {
            self.users.fetch_add(1, Relaxed);
        }
        let start = Instant::now();
        let mut active = lock(&self.active);
        loop {
            let yielding = !user
                && self.users.load(Relaxed) > 0
                && start.elapsed() < Duration::from_millis(100);
            if *active < self.capacity() && !yielding {
                break;
            }
            active = self
                .released
                .wait_timeout(active, Duration::from_millis(20))
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
        *active += 1;
        Slot {
            governor: self,
            user,
        }
    }
    /// Account for content bytes and sleep when over the configured rate.
    pub fn io(&self, bytes: u64) {
        let rate = self.limits().io_per_second as f64;
        if rate <= 0. {
            return;
        }
        let debt = {
            let mut b = lock(&self.bucket);
            let now = Instant::now();
            let refill = now.duration_since(b.updated).as_secs_f64() * rate;
            // At most a quarter second of burst.
            b.available = (b.available + refill).min(rate / 4.) - bytes as f64;
            b.updated = now;
            -b.available
        };
        if debt > 0. {
            std::thread::sleep(Duration::from_secs_f64((debt / rate).min(1.)));
        }
    }
}

const RUNNING: u8 = 0;
const PAUSED: u8 = 1;
const CANCELLED: u8 = 2;
#[derive(Default)]
struct State {
    mode: AtomicU8,
    lock: Mutex<()>,
    changed: Condvar,
    done: AtomicU64,
    total: AtomicU64,
    bytes: AtomicU64,
    finished: AtomicBool,
}
/// Shared handle for progress, pause and cancellation of one operation.
#[derive(Clone, Default)]
pub struct Job(Arc<State>);
impl Job {
    pub fn new() -> Self {
        Self::default()
    }
    /// Call between units of work. Blocks while paused, false when cancelled.
    pub fn proceed(&self) -> bool {
        let s = &self.0;
        if s.mode.load(Relaxed) == RUNNING {
            return true;
        }
        let mut guard = lock(&s.lock);
        while s.mode.load(Relaxed) == PAUSED {
            guard = s
                .changed
                .wait(guard)
                .unwrap_or_else(PoisonError::into_inner);
        }
        s.mode.load(Relaxed) != CANCELLED
    }
    fn change(&self, from: u8, to: u8) {
        let _guard = lock(&self.0.lock);
        let _ = self.0.mode.compare_exchange(from, to, Relaxed, Relaxed);
        self.0.changed.notify_all();
    }
    pub fn pause(&self) {
        self.change(RUNNING, PAUSED)
    }
    pub fn resume(&self) {
        self.change(PAUSED, RUNNING)
    }
    pub fn cancel(&self) {
        let _guard = lock(&self.0.lock);
        self.0.mode.store(CANCELLED, Relaxed);
        self.0.changed.notify_all();
    }
    pub fn cancelled(&self) -> bool {
        self.0.mode.load(Relaxed) == CANCELLED
    }
    pub fn paused(&self) -> bool {
        self.0.mode.load(Relaxed) == PAUSED
    }
    pub fn finish(&self) {
        self.0.finished.store(true, Relaxed)
    }
    pub fn finished(&self) -> bool {
        self.0.finished.load(Relaxed)
    }
    pub fn advance(&self, units: u64, bytes: u64) {
        self.0.done.fetch_add(units, Relaxed);
        self.0.bytes.fetch_add(bytes, Relaxed);
    }
    pub fn set_total(&self, total: u64) {
        self.0.total.store(total, Relaxed)
    }
    pub fn done(&self) -> u64 {
        self.0.done.load(Relaxed)
    }
    pub fn total(&self) -> u64 {
        self.0.total.load(Relaxed)
    }
    pub fn bytes(&self) -> u64 {
        self.0.bytes.load(Relaxed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::thread;

    #[test]
    fn concurrency_never_exceeds_the_budget() {
        let g = Governor::new(Limits {
            cpu_percent: 5,
            respect_battery: false,
            ..Default::default()
        });
        let (running, peak) = (AtomicUsize::new(0), AtomicUsize::new(0));
        thread::scope(|s| {
            for i in 0..16 {
                let (g, running, peak) = (&g, &running, &peak);
                s.spawn(move || {
                    for _ in 0..20 {
                        let priority = if i % 2 == 0 {
                            Priority::User
                        } else {
                            Priority::Background
                        };
                        let _slot = g.enter(priority);
                        peak.fetch_max(running.fetch_add(1, Relaxed) + 1, Relaxed);
                        thread::yield_now();
                        running.fetch_sub(1, Relaxed);
                    }
                });
            }
        });
        assert!(peak.load(Relaxed) <= g.capacity());
        assert_eq!((*lock(&g.active), g.users.load(Relaxed)), (0, 0));
    }
    #[test]
    fn pause_blocks_and_cancel_releases() {
        let job = Job::new();
        job.pause();
        let worker = {
            let job = job.clone();
            thread::spawn(move || {
                let mut n = 0;
                while job.proceed() {
                    job.advance(1, 0);
                    n += 1;
                    thread::sleep(Duration::from_millis(1));
                }
                n
            })
        };
        thread::sleep(Duration::from_millis(30));
        assert_eq!(job.done(), 0);
        job.resume();
        while job.done() == 0 {
            thread::yield_now();
        }
        job.pause();
        job.cancel();
        assert!(worker.join().unwrap() > 0);
        job.resume();
        assert!(job.cancelled());
    }
    #[test]
    fn io_rate_is_enforced() {
        let g = Governor::new(Limits {
            io_per_second: 10 << 20,
            ..Default::default()
        });
        let start = Instant::now();
        for _ in 0..30 {
            g.io(100 << 10);
        }
        // Three megabytes at ten per second, minus the allowed burst.
        assert!(start.elapsed() >= Duration::from_millis(200));
        g.set_limits(Limits::default());
        let start = Instant::now();
        g.io(u64::MAX);
        assert!(start.elapsed() < Duration::from_millis(100));
    }
}
