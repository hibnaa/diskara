//! Keeps one index per volume loaded, current and saved.
//!
//! Every enabled volume has a single follower thread. It loads the last
//! snapshot, resumes the journal or scans, and then applies changes. Name
//! search, content search and disk analysis only read the shared index.
use crate::{
    governor::{Governor, Job, Priority, lock},
    index::{Id, Index, ROOT},
    persist::{self, Header},
    scan::{Context, Exclusions, Report, read, write},
};
use diskara_platform::{
    Changes, FileSystem, Medium, Native, Position, Signal, Volume, background, flags,
    journal_position, watch,
};
use std::{
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex, RwLock, RwLockReadGuard,
        atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering::Relaxed},
    },
    thread::JoinHandle,
    time::{Duration, Instant},
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Status {
    Loading,
    /// First scan. The index already contains what was found so far.
    Scanning,
    /// The previous index stays searchable while a new one is built.
    Rescanning,
    /// Up to date and following changes.
    Live,
    /// Complete, but changes are only found by periodic scans.
    Static,
    /// The volume is not reachable. Its last index remains searchable.
    Offline,
    /// The configured memory budget does not cover this volume.
    Full,
}
pub struct Store {
    pub volume: Volume,
    index: RwLock<Index>,
    status: Mutex<Status>,
    progress: Mutex<Job>,
    /// Increases whenever entry numbers become invalid.
    epoch: AtomicU64,
    /// Increases with every visible modification.
    revision: AtomicU64,
    denied: AtomicU32,
    stop: AtomicBool,
    rescan: AtomicBool,
    elevated: AtomicBool,
    problem: Mutex<Option<String>>,
}
impl Store {
    fn new(volume: Volume) -> Self {
        let index = Index::new(&volume.root, volume.cluster);
        Self {
            index: RwLock::new(index),
            volume,
            status: Mutex::new(Status::Loading),
            progress: Mutex::default(),
            epoch: AtomicU64::new(0),
            revision: AtomicU64::new(0),
            denied: AtomicU32::new(0),
            stop: AtomicBool::new(false),
            rescan: AtomicBool::new(false),
            elevated: AtomicBool::new(false),
            problem: Mutex::default(),
        }
    }
    pub fn index(&self) -> RwLockReadGuard<'_, Index> {
        read(&self.index)
    }
    /// For the user interface, which must never wait for a writer.
    pub fn try_index(&self) -> Option<RwLockReadGuard<'_, Index>> {
        self.index.try_read().ok()
    }
    pub fn shared(&self) -> &RwLock<Index> {
        &self.index
    }
    pub fn status(&self) -> Status {
        lock(&self.status).clone()
    }
    pub fn epoch(&self) -> u64 {
        self.epoch.load(Relaxed)
    }
    pub fn revision(&self) -> u64 {
        self.revision.load(Relaxed)
    }
    pub fn denied(&self) -> u32 {
        self.denied.load(Relaxed)
    }
    /// Current scan, for progress and pause.
    pub fn progress(&self) -> Job {
        lock(&self.progress).clone()
    }
    /// Last recoverable failure, for display.
    pub fn problem(&self) -> Option<String> {
        lock(&self.problem).clone()
    }
    pub fn request_rescan(&self) {
        self.rescan.store(true, Relaxed)
    }
    /// Rebuild through the one-shot administrator helper (Windows, NTFS).
    pub fn request_elevated_scan(&self) {
        self.elevated.store(true, Relaxed)
    }
    fn set(&self, status: Status) {
        *lock(&self.status) = status;
        self.revision.fetch_add(1, Relaxed);
    }
    fn replace(&self, index: Index) {
        let mut current = write(&self.index);
        *current = index;
        // Under the lock, so readers can trust entry numbers of this epoch.
        self.epoch.fetch_add(1, Relaxed);
        drop(current);
        self.revision.fetch_add(1, Relaxed);
    }
    fn stopping(&self) -> bool {
        self.stop.load(Relaxed)
    }
}

struct Follower {
    store: Arc<Store>,
    thread: Option<JoinHandle<()>>,
}
impl Drop for Follower {
    fn drop(&mut self) {
        self.store.stop.store(true, Relaxed);
        lock(&self.store.progress).cancel();
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}
pub type Notify = Arc<dyn Fn() + Send + Sync>;

pub struct Catalog {
    followers: Mutex<Vec<Follower>>,
    pub governor: Arc<Governor>,
    directory: PathBuf,
    notify: Notify,
}
/// Shortest time between two snapshots of a changing volume.
const SAVE_INTERVAL: Duration = Duration::from_secs(15 * 60);
const RESCAN_INTERVAL: Duration = Duration::from_secs(60 * 60);
const POLL: Duration = Duration::from_millis(1000);

impl Catalog {
    /// `notify` is called from worker threads after visible changes.
    pub fn new(directory: PathBuf, governor: Arc<Governor>, notify: Notify) -> Self {
        Self {
            followers: Mutex::default(),
            governor,
            directory,
            notify,
        }
    }
    pub fn stores(&self) -> Vec<Arc<Store>> {
        lock(&self.followers)
            .iter()
            .map(|f| f.store.clone())
            .collect()
    }
    fn file(directory: &Path, volume: &Volume) -> PathBuf {
        directory.join(format!("{}.dkx", volume.key))
    }
    /// Follow exactly these volumes. Existing ones keep running unless the
    /// exclusion rules changed.
    pub fn follow(&self, volumes: Vec<Volume>, exclusions: &Exclusions, restart: bool) {
        let share = volumes.len().max(1) as u64;
        let mut old = std::mem::take(&mut *lock(&self.followers));
        if restart {
            // Joins the threads, so snapshots are not written concurrently.
            old.clear();
        }
        let mut next = Vec::new();
        for volume in volumes {
            if let Some(i) = old.iter().position(|f| f.store.volume.key == volume.key) {
                next.push(old.swap_remove(i));
                continue;
            }
            let store = Arc::new(Store::new(volume));
            let run = Run {
                file: Self::file(&self.directory, &store.volume),
                store: store.clone(),
                governor: self.governor.clone(),
                exclusions: exclusions.clone(),
                notify: self.notify.clone(),
                fs: Arc::new(Native),
                share,
            };
            let thread = std::thread::Builder::new()
                .name("follow".into())
                .spawn(move || run.main());
            match thread {
                Ok(t) => next.push(Follower {
                    store,
                    thread: Some(t),
                }),
                Err(e) => *lock(&store.problem) = Some(e.to_string()),
            }
        }
        drop(old);
        *lock(&self.followers) = next;
    }
    /// Stop following and delete all index files.
    pub fn clear(&self) -> std::io::Result<()> {
        // Joining the threads may take a moment, so not under the lock.
        let stopped = std::mem::take(&mut *lock(&self.followers));
        drop(stopped);
        let files = match std::fs::read_dir(&self.directory) {
            Ok(files) => files,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(e) => return Err(e),
        };
        for file in files.flatten() {
            let path = file.path();
            if path.extension().is_some_and(|e| e == "dkx" || e == "tmp") {
                std::fs::remove_file(path)?;
            }
        }
        Ok(())
    }
    /// Bytes of all index files.
    pub fn disk_size(&self) -> u64 {
        std::fs::read_dir(&self.directory).map_or(0, |files| {
            files
                .flatten()
                .filter(|f| f.path().extension().is_some_and(|e| e == "dkx"))
                .filter_map(|f| f.metadata().ok())
                .map(|m| m.len())
                .sum()
        })
    }
    /// The store and entry for a directory, when it is covered by an index.
    pub fn locate(&self, path: &Path) -> Option<(Arc<Store>, Id)> {
        let store = self
            .stores()
            .into_iter()
            .filter(|s| {
                crate::index::strip_root(&path.to_string_lossy(), &s.index().root).is_some()
            })
            .max_by_key(|s| s.volume.root.as_os_str().len())?;
        let id = {
            let x = store.index();
            let id = x.resolve(&[path])[0]?;
            // Below an excluded folder nothing is known.
            if x.flags(id) & (flags::EXCLUDED | flags::LINK) != 0 {
                return None;
            }
            id
        };
        Some((store, id))
    }
}

struct Run {
    store: Arc<Store>,
    governor: Arc<Governor>,
    exclusions: Exclusions,
    notify: Notify,
    fs: Arc<dyn FileSystem>,
    file: PathBuf,
    /// Volumes sharing the memory budget.
    share: u64,
}
fn fingerprint(e: &Exclusions) -> u64 {
    let mut text: Vec<String> = e.rules();
    text.sort();
    text.join("\n").bytes().fold(0xcbf2_9ce4_8422_2325, |h, b| {
        (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3)
    })
}
fn unix_now() -> u64 {
    crate::time::now().into()
}

impl Run {
    fn main(&self) {
        let rules = fingerprint(&self.exclusions);
        let mut source: Option<Box<dyn Changes>> = None;
        let mut scanned = 0;
        let mut known = false;
        if let Ok((index, header)) = persist::load(&self.file)
            && header.rules == rules
            && index.root() == self.store.index().root()
        {
            known = true;
            scanned = header.scanned;
            self.store.replace(index);
            if let Some(position) = header.position {
                source = watch(
                    &self.store.volume.root,
                    Some(position),
                    &mut std::iter::empty(),
                )
                .ok();
            }
        }
        let mut current = source.is_some();
        while !self.store.stopping() {
            if !current {
                match self.rebuild(known) {
                    Some(next) => {
                        source = next;
                        known = true;
                        scanned = unix_now();
                        self.save(source.as_deref(), scanned, rules);
                    }
                    None if self.store.stopping() => return,
                    None => {
                        // Unreachable volume or exhausted budget: try later.
                        self.pause(Duration::from_secs(5));
                        continue;
                    }
                }
            }
            self.store.set(if source.is_some() {
                Status::Live
            } else {
                Status::Static
            });
            (self.notify)();
            self.follow(&mut source, scanned, rules);
            current = false;
        }
    }
    fn pause(&self, time: Duration) {
        let end = Instant::now() + time;
        while Instant::now() < end
            && !self.store.stopping()
            && !self.store.rescan.load(Relaxed)
            && !self.store.elevated.load(Relaxed)
        {
            std::thread::sleep(Duration::from_millis(100));
        }
    }
    fn budget(&self) -> u64 {
        self.governor.limits().memory / self.share
    }
    fn context<'a>(&'a self, index: &'a RwLock<Index>, job: &'a Job, user: bool) -> Context<'a> {
        // More than half of the processors made directory reads slower in
        // measurements on NVMe, see docs/benchmarks.
        let half = std::thread::available_parallelism().map_or(1, |n| n.get().div_ceil(2));
        let workers = self.governor.workers(self.store.volume.medium).min(half);
        Context {
            fs: &*self.fs,
            index,
            governor: &self.governor,
            exclusions: &self.exclusions,
            job,
            priority: if user {
                Priority::User
            } else {
                Priority::Background
            },
            workers: if user || self.store.volume.medium == Medium::Rotational {
                workers
            } else {
                workers.div_ceil(2)
            },
            memory: self.budget(),
        }
    }
    /// Full scan. The outer option is `None` when it did not complete.
    #[allow(clippy::type_complexity)]
    fn rebuild(&self, known: bool) -> Option<Option<Box<dyn Changes>>> {
        let s = &self.store;
        s.rescan.store(false, Relaxed);
        let elevated = s.elevated.swap(false, Relaxed);
        let root = &s.volume.root;
        if self.fs.stat(root).is_err() {
            s.set(Status::Offline);
            (self.notify)();
            return None;
        }
        let job = Job::new();
        *lock(&s.progress) = job.clone();
        if s.stopping() {
            return None;
        }
        // Changes during the scan are replayed from here afterwards.
        let position = journal_position(root);
        // Without a journal, notifications have to be active before.
        let mut early = if position.is_none() && cfg!(windows) {
            watch(root, None, &mut std::iter::empty()).ok()
        } else {
            None
        };
        s.set(if known {
            Status::Rescanning
        } else {
            Status::Scanning
        });
        (self.notify)();
        let mut report = Report::default();
        let mut done = false;
        if elevated {
            match self.read_file_table(&job) {
                Ok(index) => {
                    s.replace(index);
                    done = true;
                    *lock(&s.problem) = None;
                }
                Err(e) => *lock(&s.problem) = Some(e.to_string()),
            }
        }
        if !done && known {
            // Build aside. The memory budget covers both copies briefly.
            let index = RwLock::new(Index::new(root, s.volume.cluster));
            report = self.context(&index, &job, false).scan(vec![ROOT]);
            if !report.cancelled && report.full.is_none() {
                let mut index = index.into_inner().unwrap_or_else(|e| e.into_inner());
                index.seal();
                s.replace(index);
            }
        } else if !done {
            s.replace(Index::new(root, s.volume.cluster));
            report = self.context(&s.index, &job, true).scan(vec![ROOT]);
            if !report.cancelled {
                write(&s.index).seal();
            }
        }
        job.finish();
        s.denied.store(report.denied as u32, Relaxed);
        s.revision.fetch_add(1, Relaxed);
        if report.cancelled {
            return None;
        }
        if report.full.is_some() {
            s.set(Status::Full);
            (self.notify)();
            // Partial results stay searchable. Retry only on request or when
            // the limits change.
            let budget = self.budget();
            while !s.stopping()
                && !s.rescan.load(Relaxed)
                && !s.elevated.load(Relaxed)
                && self.budget() == budget
            {
                std::thread::sleep(Duration::from_millis(200));
            }
            return None;
        }
        if let Some(position) = position
            && let Ok(source) = watch(root, Some(position), &mut std::iter::empty())
        {
            return Some(Some(source));
        }
        if early.is_none() {
            let dirs: Vec<PathBuf> = {
                let x = s.index();
                (0..x.slots() as Id)
                    .filter(|&i| {
                        x.alive(i)
                            && x.flags(i) & (flags::DIR | flags::LINK | flags::EXCLUDED)
                                == flags::DIR
                    })
                    .filter_map(|i| x.path(i))
                    .collect()
            };
            match watch(root, None, &mut dirs.into_iter()) {
                Ok(w) => early = Some(w),
                Err(e) => *lock(&s.problem) = Some(e.to_string()),
            }
        }
        Some(early)
    }
    #[cfg(windows)]
    fn read_file_table(&self, job: &Job) -> std::io::Result<Index> {
        let letter = self.store.volume.root.to_string_lossy().chars().next();
        let mut input = diskara_platform::elevate::read_file_table(letter.unwrap_or('?'))?;
        let fresh = Index::new(&self.store.volume.root, self.store.volume.cluster);
        crate::table::build(fresh, &mut input, &self.exclusions, job, self.budget())
    }
    #[cfg(not(windows))]
    fn read_file_table(&self, _: &Job) -> std::io::Result<Index> {
        Err(std::io::ErrorKind::Unsupported.into())
    }

    /// Apply changes until a rescan is necessary or the store is closed.
    fn follow(&self, source: &mut Option<Box<dyn Changes>>, scanned: u64, rules: u64) {
        let s = &self.store;
        let job = Job::new();
        let started = Instant::now();
        let mut saved = Instant::now();
        let mut unsaved = 0u64;
        let mut signals = Vec::new();
        let mut delay = POLL;
        let mut failures = 0;
        background(true);
        while !s.stopping() && !s.rescan.load(Relaxed) && !s.elevated.load(Relaxed) {
            let Some(changes) = source else {
                self.pause(Duration::from_secs(1));
                if started.elapsed() > RESCAN_INTERVAL {
                    break;
                }
                continue;
            };
            signals.clear();
            if let Err(e) = changes.poll(delay, &mut signals) {
                failures += 1;
                if failures > 3 || self.fs.stat(&s.volume.root).is_err() {
                    *lock(&s.problem) = Some(e.to_string());
                    break;
                }
                continue;
            }
            failures = 0;
            if signals.contains(&Signal::Rescan) {
                break;
            }
            if signals.is_empty() {
                delay = POLL;
            } else {
                let begin = Instant::now();
                let dirs = self.directories(&signals);
                let n = self.context(&s.index, &job, false).refresh(&dirs);
                if n > 0 {
                    unsaved += n;
                    s.revision.fetch_add(1, Relaxed);
                    (self.notify)();
                }
                // Spend at most about a tenth of the time on updates.
                delay = (begin.elapsed() * 10).clamp(POLL, Duration::from_secs(30));
            }
            let waste = {
                let x = s.index();
                x.removed() > 50_000 && x.removed() > x.len() / 5
            };
            if waste {
                let compact = s.index().compacted();
                s.replace(compact);
                (self.notify)();
            }
            if unsaved > 0 && saved.elapsed() > SAVE_INTERVAL {
                self.save(Some(&**changes), scanned, rules);
                saved = Instant::now();
                unsaved = 0;
            }
        }
        background(false);
    }
    fn directories(&self, signals: &[Signal]) -> Vec<Id> {
        let x = self.store.index();
        let paths: Vec<&Path> = signals
            .iter()
            .filter_map(|s| match s {
                Signal::Path(p) => Some(p.as_path()),
                _ => None,
            })
            .collect();
        let mut ids: Vec<Id> = signals
            .iter()
            .filter_map(|s| match s {
                // The root is not a child of any listing.
                Signal::Directory(d)
                    if d & diskara_platform::mft::RECORD_MASK == 5 && cfg!(windows) =>
                {
                    Some(ROOT)
                }
                Signal::Directory(d) => x.directory_by_file(*d),
                _ => None,
            })
            .collect();
        if !paths.is_empty() {
            ids.extend(x.resolve(&paths).into_iter().flatten());
        }
        ids
    }
    fn save(&self, source: Option<&dyn Changes>, scanned: u64, rules: u64) {
        let header = Header {
            position: source.and_then(Changes::position).or(None::<Position>),
            scanned,
            rules,
        };
        let result = persist::save(&self.store.index(), &header, &self.file);
        *lock(&self.store.problem) = result.err().map(|e| e.to_string());
    }
}

/// Scan a folder that no index covers. Uses the same model and search code.
pub fn scan_folder(
    folder: &Path,
    volume: Option<&Volume>,
    governor: &Governor,
    exclusions: &Exclusions,
    job: &Job,
) -> (Arc<Store>, Report) {
    let mut volume = volume.cloned().unwrap_or(Volume {
        key: String::new(),
        root: PathBuf::new(),
        label: String::new(),
        filesystem: String::new(),
        kind: diskara_platform::Kind::Fixed,
        medium: Medium::Unknown,
        total: 0,
        free: 0,
        cluster: 512,
    });
    volume.root = folder.to_owned();
    let store = Store::new(volume);
    let half = std::thread::available_parallelism().map_or(1, |n| n.get().div_ceil(2));
    let report = Context {
        fs: &Native,
        index: &store.index,
        governor,
        exclusions,
        job,
        priority: Priority::User,
        workers: governor.workers(store.volume.medium).min(half),
        memory: governor.limits().memory,
    }
    .scan(vec![ROOT]);
    write(&store.index).seal();
    store.set(Status::Static);
    (Arc::new(store), report)
}
