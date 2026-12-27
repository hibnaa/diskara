//! Parallel directory traversal and incremental refresh.
//!
//! Both operate on a shared [`Index`]. File system calls never run while its
//! lock is held, so searches stay responsive during a scan.
use crate::{
    glob::wildcard,
    governor::{Governor, Job, Priority, lock},
    index::{Full, Id, Index, ROOT},
};
use diskara_platform::{Entry, FileSystem, background, flags};
use std::{
    collections::{HashMap, HashSet},
    io::ErrorKind,
    path::{Path, PathBuf},
    sync::{Condvar, Mutex, PoisonError, RwLock, RwLockReadGuard, RwLockWriteGuard},
    time::Duration,
};

pub(crate) fn read<T>(l: &RwLock<T>) -> RwLockReadGuard<'_, T> {
    l.read().unwrap_or_else(PoisonError::into_inner)
}
pub(crate) fn write<T>(l: &RwLock<T>) -> RwLockWriteGuard<'_, T> {
    l.write().unwrap_or_else(PoisonError::into_inner)
}

/// Directories the user does not want to be indexed. A rule is an absolute
/// path or a name pattern such as `node_modules` or `*.cache`.
#[derive(Clone, Default, Debug, PartialEq)]
pub struct Exclusions {
    paths: HashSet<String>,
    names: Vec<String>,
}
impl Exclusions {
    pub fn new<S: AsRef<str>>(rules: impl IntoIterator<Item = S>) -> Self {
        let mut out = Self::default();
        for rule in rules {
            let rule = rule.as_ref().trim();
            if rule.is_empty() {
                continue;
            }
            if Path::new(rule).is_absolute() {
                out.paths.insert(Self::normal(Path::new(rule)));
            } else {
                out.names.push(crate::fold::fold(rule));
            }
        }
        out
    }
    fn normal(p: &Path) -> String {
        let s = p.to_string_lossy();
        if cfg!(windows) {
            s.replace('/', "\\").trim_end_matches('\\').to_lowercase()
        } else {
            s.trim_end_matches('/').to_owned()
        }
    }
    /// Normalized rules in no particular order.
    pub fn rules(&self) -> Vec<String> {
        self.paths.iter().chain(&self.names).cloned().collect()
    }
    pub fn matches(&self, dir: &Path, name: &str) -> bool {
        if !self.names.is_empty() {
            let name = crate::fold::fold(name);
            if self.names.iter().any(|p| wildcard(p, &name)) {
                return true;
            }
        }
        !self.paths.is_empty() && self.paths.contains(&Self::normal(&dir.join(name)))
    }
}

pub struct Context<'a> {
    pub fs: &'a dyn FileSystem,
    pub index: &'a RwLock<Index>,
    pub governor: &'a Governor,
    pub exclusions: &'a Exclusions,
    pub job: &'a Job,
    pub priority: Priority,
    pub workers: usize,
    /// Bytes this index may use.
    pub memory: u64,
}
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Report {
    pub entries: u64,
    pub directories: u64,
    /// Directories that exist but could not be read.
    pub denied: u64,
    pub full: Option<Full>,
    pub cancelled: bool,
}

struct Queue {
    dirs: Vec<Id>,
    busy: usize,
    stop: bool,
}
/// Directories listed before their results are committed together.
const BATCH: usize = 16;

impl Context<'_> {
    /// List `start` directories and everything below them.
    pub fn scan(&self, start: Vec<Id>) -> Report {
        let queue = Mutex::new(Queue {
            dirs: start,
            busy: 0,
            stop: false,
        });
        let ready = Condvar::new();
        let report = Mutex::new(Report::default());
        std::thread::scope(|s| {
            for i in 0..self.workers.max(1) {
                let run = || {
                    if self.priority == Priority::Background {
                        background(true);
                    }
                    self.work(&queue, &ready, &report);
                };
                let spawned = std::thread::Builder::new()
                    .name(format!("scan-{i}"))
                    .spawn_scoped(s, run);
                // One worker is enough to finish when threads run out.
                if spawned.is_err() {
                    if i == 0 {
                        self.work(&queue, &ready, &report);
                    }
                    break;
                }
            }
        });
        let mut report = report.into_inner().unwrap_or_else(PoisonError::into_inner);
        report.cancelled = self.job.cancelled();
        report
    }
    fn work(&self, queue: &Mutex<Queue>, ready: &Condvar, report: &Mutex<Report>) {
        /// Keeps the queue consistent if a worker unwinds.
        struct Busy<'a>(&'a Mutex<Queue>, &'a Condvar);
        impl Drop for Busy<'_> {
            fn drop(&mut self) {
                let mut q = lock(self.0);
                q.busy -= 1;
                q.stop |= std::thread::panicking();
                self.1.notify_all();
            }
        }
        let mut mine: Vec<Id> = Vec::with_capacity(BATCH);
        loop {
            mine.clear();
            {
                let mut q = lock(queue);
                loop {
                    if q.stop || (q.dirs.is_empty() && q.busy == 0) {
                        ready.notify_all();
                        return;
                    }
                    if !q.dirs.is_empty() {
                        break;
                    }
                    q = ready
                        .wait_timeout(q, Duration::from_millis(100))
                        .unwrap_or_else(PoisonError::into_inner)
                        .0;
                }
                // Last in, first out keeps the frontier small.
                let n = (q.dirs.len() / self.workers.max(1)).clamp(1, BATCH);
                let at = q.dirs.len() - n;
                mine.extend(q.dirs.drain(at..));
                q.busy += 1;
            }
            let _busy = Busy(queue, ready);
            if !self.job.proceed() {
                lock(queue).stop = true;
                return;
            }
            let _slot = self.governor.enter(self.priority);
            let (next, part) = self.list_batch(&mine);
            {
                let mut r = lock(report);
                r.entries += part.entries;
                r.directories += part.directories;
                r.denied += part.denied;
                r.full = r.full.or(part.full);
            }
            let mut q = lock(queue);
            q.dirs.extend(next);
            q.stop |= part.full.is_some();
        }
    }
    fn list_batch(&self, dirs: &[Id]) -> (Vec<Id>, Report) {
        let paths: Vec<Option<PathBuf>> = {
            let x = read(self.index);
            dirs.iter().map(|&d| x.path(d)).collect()
        };
        let mut listed = Vec::with_capacity(dirs.len());
        let mut report = Report::default();
        for (&dir, path) in dirs.iter().zip(&paths) {
            let Some(path) = path else { continue };
            let mut entries = Vec::new();
            let failed = match self.fs.list(path, &mut entries) {
                Ok(()) => false,
                // Deleted between discovery and listing.
                Err(e) if e.kind() == ErrorKind::NotFound => false,
                Err(_) => {
                    report.denied += 1;
                    true
                }
            };
            for e in &mut entries {
                if e.is_dir() && self.exclusions.matches(path, &e.name) {
                    e.flags |= flags::EXCLUDED;
                }
            }
            report.directories += 1;
            report.entries += entries.len() as u64;
            listed.push((dir, entries, failed));
        }
        let mut next = Vec::new();
        let mut x = write(self.index);
        if x.memory() > self.memory {
            report.full = Some(Full::Memory);
            return (next, report);
        }
        for (dir, entries, failed) in listed {
            if failed {
                x.mark(dir, flags::DENIED);
            }
            for e in entries {
                match x.push(dir, &e) {
                    Ok(id) if descend(&e) => next.push(id),
                    Ok(_) => {}
                    Err(full) => {
                        report.full = Some(full);
                        return (next, report);
                    }
                }
            }
        }
        self.job.advance(report.entries, 0);
        (next, report)
    }

    /// Bring directories up to date after change notifications. Returns the
    /// number of index modifications.
    pub fn refresh(&self, dirs: &[Id]) -> u64 {
        let mut changes = 0;
        let mut pending: Vec<Id> = dirs.to_vec();
        // A directory whose recorded path is out of date becomes readable
        // once the move of an ancestor has been applied, so retry those.
        for _ in 0..16 {
            pending.sort_unstable();
            pending.dedup();
            let before = changes;
            let mut again = Vec::new();
            for chunk in pending.chunks(256) {
                if !self.job.proceed() {
                    return changes;
                }
                changes += self.refresh_chunk(chunk, &mut again);
            }
            pending = again;
            if pending.is_empty() || changes == before {
                break;
            }
        }
        changes
    }
    fn refresh_chunk(&self, dirs: &[Id], again: &mut Vec<Id>) -> u64 {
        let slot = self.governor.enter(self.priority);
        let mut moved = Vec::new();
        let paths: Vec<_> = {
            let x = read(self.index);
            dirs.iter()
                .filter(|&&d| x.alive(d) && x.is_dir(d) && descend_flags(x.flags(d)))
                .filter_map(|&d| Some((d, x.path(d)?, x.file_id(d))))
                .collect()
        };
        let mut listed: HashMap<Id, (Vec<Entry>, Option<Entry>)> = HashMap::new();
        let mut denied = Vec::new();
        for (dir, path, file) in paths {
            let mut entries = Vec::new();
            match self.fs.list(&path, &mut entries) {
                Ok(()) => {}
                // Moved or deleted. The parent's notification decides.
                Err(e) if e.kind() == ErrorKind::NotFound => {
                    again.push(dir);
                    continue;
                }
                Err(_) => {
                    denied.push(dir);
                    continue;
                }
            }
            for e in &mut entries {
                if e.is_dir() && self.exclusions.matches(&path, &e.name) {
                    e.flags |= flags::EXCLUDED;
                }
            }
            let own = self.fs.stat(&path).ok();
            // Another directory may have taken over the recorded path.
            if dir != ROOT && file != 0 && own.as_ref().is_none_or(|e| e.id != file) {
                again.push(dir);
                continue;
            }
            listed.insert(dir, (entries, own));
        }
        // One pass over all parents finds the known children.
        let mut known: HashMap<Id, Vec<Id>> = HashMap::new();
        {
            let x = read(self.index);
            for id in 1..x.slots() as Id {
                let parent = x.parents[id as usize];
                if listed.contains_key(&parent) && x.alive(id) {
                    known.entry(parent).or_default().push(id);
                }
            }
        }
        let mut changes = 0;
        let mut fresh = Vec::new();
        let mut stale = Vec::new();
        for (dir, (entries, own)) in listed {
            let children = known.remove(&dir).unwrap_or_default();
            // Short exclusive sections keep concurrent searches fast.
            let mut x = write(self.index);
            if let Some(mut own) = own
                && dir != ROOT
            {
                own.flags |= x.flags(dir) & flags::EXCLUDED;
                changes += u64::from(x.set_metadata(dir, &own));
            }
            // Children relocated a moment ago may already have another name.
            let mut by_name: HashMap<String, Id> = children
                .iter()
                .filter(|&&id| x.parent(id) == dir)
                .map(|&id| (x.name(id), id))
                .collect();
            for e in entries {
                if let Some(&id) = by_name.get(&e.name)
                    && x.is_dir(id) == e.is_dir()
                    && (!e.is_dir() || x.file_id(id) == e.id)
                {
                    by_name.remove(&e.name);
                    let mut e = e;
                    e.flags |= x.flags(id) & flags::DENIED;
                    x.files[id as usize] = e.id;
                    changes += u64::from(x.set_metadata(id, &e));
                    continue;
                }
                changes += 1;
                if descend(&e)
                    && let Some(id) = x.directory_by_file(e.id)
                    && id != ROOT
                    && !x.within(dir, id)
                {
                    x.relocate(id, dir, &e.name);
                    x.set_metadata(id, &e);
                    moved.push(id);
                    continue;
                }
                match x.push(dir, &e) {
                    Ok(id) if descend(&e) => fresh.push(id),
                    Ok(_) => {}
                    Err(_) => return changes,
                }
            }
            stale.extend(by_name.into_values().map(|id| (dir, id)));
        }
        if !stale.is_empty() || !denied.is_empty() {
            let mut x = write(self.index);
            let mut tree = false;
            for (dir, id) in stale {
                // Skip entries that were just moved elsewhere.
                if x.alive(id) && x.parent(id) == dir && !moved.contains(&id) {
                    tree |= x.is_dir(id);
                    x.remove(id);
                    changes += 1;
                }
            }
            for dir in denied {
                x.mark(dir, flags::DENIED);
            }
            if tree {
                x.remove_orphans();
            }
        }
        // The workers of the scan enter on their own. Waiting for them with a
        // slot in hand would never end when it is the only one.
        drop(slot);
        if !fresh.is_empty() {
            changes += self.scan(fresh).entries;
        }
        again.extend(moved);
        changes
    }
}
fn descend_flags(f: u16) -> bool {
    f & (flags::LINK | flags::EXCLUDED) == 0
}
fn descend(e: &Entry) -> bool {
    e.is_dir() && descend_flags(e.flags)
}
