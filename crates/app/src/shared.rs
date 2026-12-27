//! State shared between the window and background threads.
use diskara_engine::{
    catalog::{Catalog, Status, Store, scan_folder},
    governor::{Governor, Job, Limits},
    index::{Id as Entry, Index, ROOT},
    scan::Exclusions,
};
use diskara_platform::Volume;
use nativyra::{Dispatcher, Id};
use std::{
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, MutexGuard, OnceLock, PoisonError, RwLockReadGuard,
        atomic::{AtomicBool, Ordering::AcqRel, Ordering::Acquire, Ordering::Release},
        mpsc,
    },
    thread::JoinHandle,
    time::{Duration, Instant},
};

pub fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Coalesced requests for `Application::wake`.
pub struct Wake {
    dispatcher: OnceLock<Dispatcher>,
    target: Id,
    pending: AtomicBool,
}
impl Wake {
    pub fn call(&self) {
        if let Some(d) = self.dispatcher.get()
            && !self.pending.swap(true, AcqRel)
        {
            d.wake(self.target);
        }
    }
    pub fn connect(&self, d: Dispatcher) {
        let _ = self.dispatcher.set(d);
    }
    /// Call before looking at shared state.
    pub fn received(&self) {
        self.pending.store(false, Release);
    }
}

/// One background operation. Dropping it cancels the work and ignores its
/// result.
pub struct Task<T> {
    pub job: Job,
    slot: Arc<Mutex<Option<T>>>,
    running: Arc<AtomicBool>,
}
impl<T: Send + 'static> Task<T> {
    pub fn start(wake: &Arc<Wake>, work: impl FnOnce(&Job) -> T + Send + 'static) -> Self {
        struct Done(Arc<AtomicBool>, Arc<Wake>);
        impl Drop for Done {
            fn drop(&mut self) {
                self.0.store(false, Release);
                self.1.call();
            }
        }
        let task = Self {
            job: Job::new(),
            slot: Arc::default(),
            running: Arc::new(AtomicBool::new(true)),
        };
        // Also reports completion when the thread cannot start or panics.
        let done = Done(task.running.clone(), wake.clone());
        let (job, slot) = (task.job.clone(), task.slot.clone());
        let _ = std::thread::Builder::new()
            .name("task".into())
            .spawn(move || {
                let done = done;
                let value = work(&job);
                *lock(&slot) = Some(value);
                drop(done);
            });
        task
    }
    pub fn running(&self) -> bool {
        self.running.load(Acquire)
    }
    pub fn take(&self) -> Option<T> {
        lock(&self.slot).take()
    }
}
impl<T> Drop for Task<T> {
    fn drop(&mut self) {
        self.job.cancel();
    }
}

pub enum Command {
    Follow {
        volumes: Vec<Volume>,
        exclusions: Exclusions,
        restart: bool,
    },
    /// Delete all index files. Follow with `Follow`.
    Clear,
}

pub struct Core {
    pub catalog: Arc<Catalog>,
    pub governor: Arc<Governor>,
    pub wake: Arc<Wake>,
    pub directory: PathBuf,
    /// Short message for the status bar.
    pub notice: Mutex<Option<String>>,
    commands: Mutex<Option<mpsc::Sender<Command>>>,
    keeper: Mutex<Option<JoinHandle<()>>>,
    /// Last folder scanned outside the indexed volumes.
    folder: Mutex<Option<Scanned>>,
}
struct Scanned {
    path: PathBuf,
    exclusions: Exclusions,
    store: Arc<Store>,
    at: Instant,
}
/// How long a one-time folder scan may be reused.
const REUSE: Duration = Duration::from_secs(30);

impl Core {
    pub fn new(directory: PathBuf, limits: Limits, target: Id) -> Arc<Self> {
        let wake = Arc::new(Wake {
            dispatcher: OnceLock::new(),
            target,
            pending: AtomicBool::new(false),
        });
        let governor = Arc::new(Governor::new(limits));
        let notify = wake.clone();
        let catalog = Arc::new(Catalog::new(
            directory.clone(),
            governor.clone(),
            Arc::new(move || notify.call()),
        ));
        let (commands, received) = mpsc::channel();
        let (keeper, done) = (catalog.clone(), wake.clone());
        // Starting and stopping volumes waits for their threads.
        let keeper = std::thread::Builder::new()
            .name("catalog".into())
            .spawn(move || {
                for command in received {
                    match command {
                        Command::Follow {
                            volumes,
                            exclusions,
                            restart,
                        } => keeper.follow(volumes, &exclusions, restart),
                        Command::Clear => {
                            let _ = keeper.clear();
                        }
                    }
                    done.call();
                }
                keeper.follow(Vec::new(), &Exclusions::default(), false);
            })
            .ok();
        Arc::new(Self {
            catalog,
            governor,
            wake,
            directory,
            notice: Mutex::default(),
            commands: Mutex::new(Some(commands)),
            keeper: Mutex::new(keeper),
            folder: Mutex::default(),
        })
    }
    pub fn send(&self, command: Command) {
        if let Some(c) = &*lock(&self.commands) {
            let _ = c.send(command);
        }
    }
    /// Save and stop all volumes.
    pub fn stop(&self) {
        lock(&self.commands).take();
        if let Some(k) = lock(&self.keeper).take() {
            let _ = k.join();
        }
    }
    pub fn notify(&self, message: impl Into<String>) {
        *lock(&self.notice) = Some(message.into());
        self.wake.call();
    }
    /// Release a one-time folder index that is no longer reused.
    pub fn tidy(&self) {
        let mut folder = lock(&self.folder);
        if folder.as_ref().is_some_and(|s| s.at.elapsed() > REUSE) {
            *folder = None;
        }
    }
    /// Find or create an index for a folder. With `complete`, an unfinished
    /// index is not used: volumes are waited for and folders are scanned.
    pub fn resolve(
        &self,
        path: &Path,
        complete: bool,
        exclusions: &Exclusions,
        job: &Job,
    ) -> Option<(Arc<Store>, Entry)> {
        while job.proceed() {
            let covering = self
                .catalog
                .stores()
                .into_iter()
                .filter(|s| path.starts_with(&s.volume.root))
                .max_by_key(|s| s.volume.root.as_os_str().len());
            let Some(store) = covering else { break };
            let whole = store.volume.root == path;
            match store.status() {
                Status::Loading => {}
                Status::Scanning if complete && whole => {}
                Status::Scanning if complete => break,
                Status::Full => break,
                _ => match self.catalog.locate(path) {
                    Some(found) => return Some(found),
                    None => break,
                },
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        if job.cancelled() {
            return None;
        }
        if let Some(s) = &*lock(&self.folder)
            && s.path == path
            && s.exclusions == *exclusions
            && s.at.elapsed() < REUSE
        {
            return Some((s.store.clone(), ROOT));
        }
        if !path.is_dir() {
            return None;
        }
        let volumes = diskara_platform::volumes();
        let volume = volumes
            .iter()
            .filter(|v| path.starts_with(&v.root))
            .max_by_key(|v| v.root.as_os_str().len());
        let (store, report) = scan_folder(path, volume, &self.governor, exclusions, job);
        if report.cancelled {
            return None;
        }
        *lock(&self.folder) = Some(Scanned {
            path: path.to_owned(),
            exclusions: exclusions.clone(),
            store: store.clone(),
            at: Instant::now(),
        });
        Some((store, ROOT))
    }
}

/// Read access for drawing. Waits a few milliseconds at most.
pub fn peek(store: &Store) -> Option<RwLockReadGuard<'_, Index>> {
    let start = Instant::now();
    loop {
        if let Some(x) = store.try_index() {
            return Some(x);
        }
        if start.elapsed() > Duration::from_millis(8) {
            return None;
        }
        std::thread::yield_now();
    }
}
