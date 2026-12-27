//! The whole pipeline against a real directory on the test machine.
use diskara_engine::{
    catalog::{Catalog, Status, Store},
    governor::{Governor, Job},
    platform::{Kind, Medium, Volume},
    query::{Options, Query},
    scan::Exclusions,
};
use std::{
    fs,
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant},
};

struct Dir(PathBuf);
impl Dir {
    fn new(name: &str) -> Self {
        let p = std::env::temp_dir().join(format!("diskara-catalog-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&p);
        fs::create_dir_all(p.join("files")).unwrap();
        Self(p)
    }
    fn files(&self) -> PathBuf {
        self.0.join("files")
    }
    fn catalog(&self) -> Catalog {
        Catalog::new(
            self.0.join("data"),
            Arc::new(Governor::default()),
            Arc::new(|| {}),
        )
    }
    fn follow(&self, c: &Catalog, rules: &[&str]) -> Arc<Store> {
        let volume = Volume {
            key: "test".into(),
            root: self.files(),
            label: String::new(),
            filesystem: String::new(),
            kind: Kind::Fixed,
            medium: Medium::Solid,
            total: 0,
            free: 0,
            cluster: 512,
        };
        c.follow(vec![volume], &Exclusions::new(rules), true);
        c.stores()[0].clone()
    }
}
impl Drop for Dir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
fn wait(what: &str, mut f: impl FnMut() -> bool) {
    let start = Instant::now();
    while !f() {
        assert!(
            start.elapsed() < Duration::from_secs(30),
            "timed out: {what}"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}
fn count(s: &Store, text: &str) -> usize {
    let q = Query::parse(text, Options::default()).unwrap();
    q.search(&s.index(), None, 2, &Job::new()).unwrap().len()
}

#[test]
fn follows_changes_and_survives_restart_and_corruption() {
    let d = Dir::new("life");
    fs::create_dir(d.files().join("sub")).unwrap();
    fs::write(d.files().join("sub/first.txt"), "1").unwrap();
    let c = d.catalog();
    let s = d.follow(&c, &[]);
    wait("live", || s.status() == Status::Live);
    assert_eq!(count(&s, "first"), 1);
    fs::write(d.files().join("sub/second.txt"), "22").unwrap();
    fs::rename(d.files().join("sub"), d.files().join("renamed")).unwrap();
    wait("change", || {
        count(&s, "second") == 1 && count(&s, "folder: renamed") == 1
    });
    let (_, id) = c.locate(&d.files().join("renamed")).unwrap();
    assert_eq!(s.index().path(id).unwrap(), d.files().join("renamed"));
    fs::remove_dir_all(d.files().join("renamed")).unwrap();
    wait("removal", || s.index().is_empty());
    drop((s, c));

    let file = d.0.join("data/test.dkx");
    assert!(file.exists());
    fs::write(d.files().join("offline.txt"), "3").unwrap();
    let c = d.catalog();
    let s = d.follow(&c, &[]);
    wait("restart", || {
        s.status() == Status::Live && count(&s, "offline") == 1
    });
    drop((s, c));

    fs::write(&file, "garbage").unwrap();
    let c = d.catalog();
    let s = d.follow(&c, &[]);
    wait("recovery", || {
        s.status() == Status::Live && count(&s, "offline") == 1
    });
    drop(s);
    c.clear().unwrap();
    assert!(!file.exists());
}

#[test]
fn exclusions_rescan_and_disconnect() {
    let d = Dir::new("rules");
    for p in ["keep", "private"] {
        fs::create_dir(d.files().join(p)).unwrap();
        fs::write(d.files().join(p).join("data"), "x").unwrap();
    }
    let c = d.catalog();
    let s = d.follow(&c, &["private"]);
    wait("live", || s.status() == Status::Live);
    assert_eq!(count(&s, "data"), 1);
    assert!(c.locate(&d.files().join("private")).is_none());
    fs::write(d.files().join("private/data2"), "x").unwrap();
    fs::write(d.files().join("keep/data3"), "x").unwrap();
    wait("change", || count(&s, "data3") == 1);
    assert_eq!(count(&s, "data2"), 0);
    // Different rules invalidate the snapshot.
    let s = d.follow(&c, &[]);
    wait("all", || s.status() == Status::Live);
    assert_eq!(count(&s, "data"), 4, "{:?}", s.problem());
    let epoch = s.epoch();
    s.request_rescan();
    wait("rescan", || s.epoch() > epoch && s.status() == Status::Live);
    assert!(c.locate(Path::new("Q:/elsewhere")).is_none());

    // The volume disappears. Its contents stay searchable until it is back.
    let away = d.0.join("away");
    wait("detach", || fs::rename(d.files(), &away).is_ok());
    s.request_rescan();
    wait("offline", || s.status() == Status::Offline);
    assert_eq!(count(&s, "data"), 4);
    fs::write(away.join("late"), "x").unwrap();
    fs::rename(&away, d.files()).unwrap();
    wait("online", || {
        s.status() == Status::Live && count(&s, "late") == 1
    });
}
