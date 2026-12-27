//! Scanner behavior on synthetic trees with injected failures.
use diskara_engine::{
    governor::{Governor, Job, Limits, Priority},
    index::{Full, Index, ROOT},
    platform::{Entry, FileSystem, flags},
    scan::{Context, Exclusions, Report},
};
use std::{
    collections::{BTreeMap, BTreeSet},
    io,
    path::{Path, PathBuf},
    sync::{
        Mutex, RwLock,
        atomic::{AtomicU64, Ordering},
    },
};

fn root() -> PathBuf {
    if cfg!(windows) { r"C:\" } else { "/" }.into()
}
/// In-memory tree keyed by path.
#[derive(Default)]
struct Fake {
    nodes: Mutex<BTreeMap<PathBuf, Entry>>,
    denied: Mutex<BTreeSet<PathBuf>>,
    next: AtomicU64,
    offline: std::sync::atomic::AtomicBool,
}
impl Fake {
    fn add(&self, path: &str, size: Option<u64>) {
        let p = root().join(path);
        let e = Entry {
            name: p.file_name().unwrap().to_str().unwrap().into(),
            id: self.next.fetch_add(1, Ordering::Relaxed) + 100,
            size: size.unwrap_or(0),
            allocated: size.unwrap_or(0),
            created: 1,
            modified: 1,
            flags: if size.is_none() { flags::DIR } else { 0 },
        };
        self.nodes.lock().unwrap().insert(p, e);
    }
    fn remove(&self, path: &str) {
        let p = root().join(path);
        self.nodes.lock().unwrap().retain(|k, _| !k.starts_with(&p));
    }
    fn rename(&self, from: &str, to: &str) {
        let (from, to) = (root().join(from), root().join(to));
        let mut n = self.nodes.lock().unwrap();
        let old = std::mem::take(&mut *n);
        for (k, mut e) in old {
            if let Ok(rest) = k.strip_prefix(&from) {
                let k = if rest.as_os_str().is_empty() {
                    to.clone()
                } else {
                    to.join(rest)
                };
                e.name = k.file_name().unwrap().to_str().unwrap().into();
                n.insert(k, e);
            } else {
                n.insert(k, e);
            }
        }
    }
    fn paths(&self) -> BTreeSet<PathBuf> {
        self.nodes.lock().unwrap().keys().cloned().collect()
    }
}
impl FileSystem for Fake {
    fn list(&self, dir: &Path, out: &mut Vec<Entry>) -> io::Result<()> {
        if self.offline.load(Ordering::Relaxed) {
            return Err(io::Error::other("device not connected"));
        }
        if self.denied.lock().unwrap().contains(dir) {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        let n = self.nodes.lock().unwrap();
        if dir != root() && !n.contains_key(dir) {
            return Err(io::ErrorKind::NotFound.into());
        }
        out.extend(
            n.range(dir.to_path_buf()..)
                .take_while(|(k, _)| k.starts_with(dir))
                .filter(|(k, _)| k.parent() == Some(dir))
                .map(|(_, e)| e.clone()),
        );
        Ok(())
    }
    fn stat(&self, path: &Path) -> io::Result<Entry> {
        let n = self.nodes.lock().unwrap();
        n.get(path).cloned().ok_or(io::ErrorKind::NotFound.into())
    }
}

struct Harness {
    fs: Fake,
    index: RwLock<Index>,
    governor: Governor,
    exclusions: Exclusions,
    job: Job,
    memory: u64,
}
impl Harness {
    fn new() -> Self {
        Self {
            fs: Fake::default(),
            index: RwLock::new(Index::new(&root(), 1)),
            governor: Governor::default(),
            exclusions: Exclusions::default(),
            job: Job::new(),
            memory: u64::MAX,
        }
    }
    fn context(&self) -> Context<'_> {
        Context {
            fs: &self.fs,
            index: &self.index,
            governor: &self.governor,
            exclusions: &self.exclusions,
            job: &self.job,
            priority: Priority::User,
            workers: 4,
            memory: self.memory,
        }
    }
    fn scan(&self) -> Report {
        self.context().scan(vec![ROOT])
    }
    fn refresh(&self, dirs: &[&str]) -> u64 {
        let paths: Vec<_> = dirs.iter().map(|d| root().join(d)).collect();
        let paths: Vec<_> = paths.iter().map(PathBuf::as_path).collect();
        let ids: Vec<_> = self
            .index
            .read()
            .unwrap()
            .resolve(&paths)
            .into_iter()
            .flatten()
            .collect();
        self.context().refresh(&ids)
    }
    fn paths(&self) -> BTreeSet<PathBuf> {
        let x = self.index.read().unwrap();
        let all: Vec<_> = (1..x.slots() as u32)
            .filter(|&i| x.alive(i))
            .map(|i| x.path(i).unwrap())
            .collect();
        let set: BTreeSet<_> = all.iter().cloned().collect();
        assert_eq!(all.len(), set.len(), "duplicate entries");
        assert_eq!(x.len(), set.len());
        set
    }
    fn assert_synced(&self) {
        assert_eq!(self.paths(), self.fs.paths());
    }
}

#[test]
fn deep_and_wide_trees() {
    let h = Harness::new();
    let mut p = String::new();
    for i in 0..600 {
        p += &format!("d{i}/");
        h.fs.add(p.trim_end_matches('/'), None);
    }
    for i in 0..5000 {
        h.fs.add(&format!("f{i}"), Some(i));
    }
    let r = h.scan();
    assert_eq!((r.entries, r.directories, r.denied), (5600, 601, 0));
    h.assert_synced();
}

#[test]
fn refresh_tracks_every_kind_of_change() {
    let h = Harness::new();
    for d in ["a", "a/b", "a/b/c", "z"] {
        h.fs.add(d, None);
    }
    for f in ["a/1", "a/b/2", "a/b/c/3", "z/4"] {
        h.fs.add(f, Some(1));
    }
    h.scan();
    assert_eq!(h.refresh(&["", "a", "z"]), 0);
    // Move a subtree, rename a directory, replace a file with a directory.
    h.fs.rename("a/b", "z/moved");
    h.fs.rename("a/1", "a/one");
    h.fs.remove("z/4");
    h.fs.add("z/4", None);
    h.fs.add("z/4/new", Some(5));
    assert!(h.refresh(&["a", "z"]) > 0);
    h.assert_synced();
    h.fs.rename("z", "Z2");
    h.refresh(&[""]);
    h.assert_synced();
    // Delete and recreate under the same name with another identity.
    h.fs.remove("Z2/moved");
    h.fs.add("Z2/moved", None);
    h.fs.add("Z2/moved/x", Some(9));
    h.refresh(&["Z2"]);
    h.assert_synced();
    h.fs.remove("Z2");
    h.refresh(&["", "Z2"]);
    h.assert_synced();
    h.fs.add("a/one", Some(77));
    h.refresh(&["a"]);
    let x = h.index.read().unwrap();
    let id = (1..x.slots() as u32).find(|&i| x.alive(i) && x.name(i) == "one");
    assert_eq!(x.size(id.unwrap()), 77);
}

/// Random operations, always refreshing only the touched directories.
#[test]
fn refresh_scans_new_folders_with_a_single_slot() {
    let h = Harness {
        governor: Governor::with_processors(Limits::default(), 1),
        ..Harness::new()
    };
    assert_eq!(h.governor.capacity(), 1);
    let (done, result) = std::sync::mpsc::channel();
    // A deadlock must fail the test instead of blocking the test run.
    std::thread::spawn(move || {
        h.scan();
        h.fs.add("new", None);
        h.fs.add("new/deep", None);
        h.fs.add("new/deep/file.txt", Some(1));
        let changes = h.refresh(&[""]);
        h.assert_synced();
        done.send(changes)
    });
    let changes = result
        .recv_timeout(std::time::Duration::from_secs(10))
        .expect("refresh waits for its own slot");
    assert_eq!(changes, 3);
}
#[test]
fn random_churn_converges() {
    let h = Harness::new();
    h.scan();
    let mut seed = 42u64;
    let mut random = move |n: usize| {
        seed = seed
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        (seed >> 33) as usize % n
    };
    let rel = |p: &Path| p.strip_prefix(root()).unwrap().to_str().unwrap().to_owned();
    // Journals report the identity a directory has at the time of a change.
    let identity = |p: &Path| h.fs.nodes.lock().unwrap().get(p).map_or(0, |e| e.id);
    let up = |p: &str| identity(root().join(p).parent().unwrap());
    for step in 0..1500 {
        let mut dirty = BTreeSet::new();
        for _ in 0..1 + random(5) {
            let all: Vec<_> = {
                let n = h.fs.nodes.lock().unwrap();
                n.iter().map(|(k, e)| (rel(k), e.is_dir())).collect()
            };
            let dirs: Vec<_> = std::iter::once(String::new())
                .chain(all.iter().filter(|e| e.1).map(|e| e.0.clone()))
                .collect();
            let dir = dirs[random(dirs.len())].clone();
            let name = Path::new(&dir).join(format!("N{}", random(12)));
            let name = name.to_str().unwrap();
            let taken = all.iter().any(|(p, _)| p == name);
            match random(5) {
                0 | 1 if !taken => h.fs.add(name, None),
                2 if !taken => h.fs.add(name, Some(random(100) as u64)),
                3 if !all.is_empty() => {
                    let from = &all[random(all.len())].0;
                    if taken || Path::new(name).starts_with(from) {
                        continue;
                    }
                    dirty.insert(up(from));
                    h.fs.rename(from, name);
                }
                4 if !all.is_empty() => {
                    let p = &all[random(all.len())].0;
                    dirty.insert(up(p));
                    h.fs.remove(p);
                    continue;
                }
                _ => continue,
            }
            dirty.insert(identity(&root().join(&dir)));
        }
        let ids: Vec<_> = {
            let x = h.index.read().unwrap();
            dirty
                .iter()
                .filter_map(|&d| {
                    if d == 0 {
                        Some(ROOT)
                    } else {
                        x.directory_by_file(d)
                    }
                })
                .collect()
        };
        h.context().refresh(&ids);
        assert_eq!(h.paths(), h.fs.paths(), "step {step} dirty {dirty:?}");
        if step % 100 == 99 {
            let compact = h.index.read().unwrap().compacted();
            *h.index.write().unwrap() = compact;
            h.assert_synced();
        }
    }
}

#[test]
fn failures_exclusions_and_limits_stay_local() {
    let mut h = Harness::new();
    for d in ["ok", "secret", "node_modules", "ok/private"] {
        h.fs.add(d, None);
        h.fs.add(&format!("{d}/file"), Some(1));
    }
    h.fs.denied.lock().unwrap().insert(root().join("secret"));
    let private = root().join("ok").join("private");
    h.exclusions = Exclusions::new(["NODE_*", private.to_str().unwrap()]);
    let r = h.scan();
    assert_eq!((r.denied, r.full, r.cancelled), (1, None, false));
    let names: Vec<_> = h.paths().iter().map(|p| p.display().to_string()).collect();
    assert_eq!(names.iter().filter(|p| p.ends_with("file")).count(), 1);
    // Refreshing keeps exclusions and tolerates a disconnected device.
    h.refresh(&["", "ok"]);
    assert_eq!(h.paths().len(), names.len());
    h.fs.offline.store(true, Ordering::Relaxed);
    h.refresh(&["", "ok"]);
    assert_eq!(h.paths().len(), names.len());

    let mut h = Harness::new();
    for i in 0..3000 {
        h.fs.add(&format!("d{i}"), None);
        h.fs.add(&format!("d{i}/file"), Some(1));
    }
    h.memory = 200_000;
    assert_eq!(h.scan().full, Some(Full::Memory));
    assert!(h.index.read().unwrap().memory() < 600_000);

    let h = Harness::new();
    h.fs.add("x", Some(1));
    h.job.cancel();
    let r = h.scan();
    assert!(r.cancelled && r.entries == 0);
}
