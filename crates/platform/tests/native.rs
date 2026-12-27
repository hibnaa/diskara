//! Behavior of the real adapters on the machine running the tests.
use diskara_platform::*;
use std::{
    fs,
    path::PathBuf,
    time::{Duration, Instant},
};

struct Dir(PathBuf);
impl Dir {
    fn new(name: &str) -> Self {
        let p = std::env::temp_dir().join(format!("diskara-{name}-{}", std::process::id()));
        fs::create_dir_all(&p).unwrap();
        Self(fs::canonicalize(p).unwrap())
    }
}
impl Drop for Dir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn listing_matches_stat_and_hard_links_share_identity() {
    let d = Dir::new("list");
    fs::write(d.0.join("Işık.txt"), vec![1u8; 10_000]).unwrap();
    fs::hard_link(d.0.join("Işık.txt"), d.0.join("link")).unwrap();
    fs::create_dir(d.0.join("sub")).unwrap();
    let mut out = Vec::new();
    Native.list(&d.0, &mut out).unwrap();
    out.sort_by(|a, b| a.name.cmp(&b.name));
    let names: Vec<_> = out.iter().map(|e| e.name.as_str()).collect();
    assert_eq!(names, ["Işık.txt", "link", "sub"]);
    assert_eq!(out[0].id, out[1].id);
    assert!(out[2].is_dir() && !out[0].is_dir());
    let s = Native.stat(&d.0.join("link")).unwrap();
    assert_eq!((s.size, s.id), (10_000, out[0].id));
    assert!(s.allocated >= 10_000);
    assert!(s.modified > 1_700_000_000);
    assert!(Native.list(&d.0.join("missing"), &mut out).is_err());
}

#[cfg(windows)]
#[test]
fn junctions_are_links_and_long_paths_work() {
    let d = Dir::new("junction");
    fs::create_dir(d.0.join("target")).unwrap();
    let ok = std::process::Command::new("cmd")
        .args(["/c", "mklink", "/J", "loop", "."])
        .current_dir(d.0.to_string_lossy().trim_start_matches(r"\\?\"))
        .output()
        .unwrap();
    assert!(ok.status.success());
    let mut out = Vec::new();
    Native.list(&d.0, &mut out).unwrap();
    let e = out.iter().find(|e| e.name == "loop").unwrap();
    assert_eq!(
        e.flags & (flags::LINK | flags::DIR),
        flags::LINK | flags::DIR
    );
    let mut deep = d.0.clone();
    for _ in 0..12 {
        deep.push("x".repeat(100));
    }
    fs::create_dir_all(&deep).unwrap();
    fs::write(deep.join("end. "), "").unwrap();
    let plain = PathBuf::from(deep.to_string_lossy().trim_start_matches(r"\\?\"));
    out.clear();
    Native.list(&plain, &mut out).unwrap();
    assert_eq!(out[0].name, "end. ");
    fs::remove_dir(d.0.join("loop")).unwrap();
}

#[cfg(windows)]
#[test]
fn sparse_files_report_real_allocation() {
    let d = Dir::new("sparse");
    let p = d.0.join("s.bin");
    fs::write(&p, "x").unwrap();
    let ok = std::process::Command::new("fsutil")
        .args(["sparse", "setflag"])
        .arg(p.to_string_lossy().trim_start_matches(r"\\?\"))
        .output()
        .unwrap();
    assert!(ok.status.success());
    let f = fs::OpenOptions::new().write(true).open(&p).unwrap();
    f.set_len(64 << 20).unwrap();
    drop(f);
    let mut out = Vec::new();
    Native.list(&d.0, &mut out).unwrap();
    assert_eq!(out[0].size, 64 << 20);
    assert!(out[0].flags & flags::SPARSE != 0);
    assert!(out[0].allocated < 1 << 20, "{}", out[0].allocated);
}

#[test]
fn changes_are_reported_for_the_parent_directory() {
    let d = Dir::new("watch");
    let sub = d.0.join("sub");
    fs::create_dir(&sub).unwrap();
    let volume = volumes()
        .into_iter()
        .filter(|v| {
            let root = v.root.to_string_lossy().to_lowercase();
            let here = d.0.to_string_lossy().to_lowercase();
            here.trim_start_matches(r"\\?\").starts_with(&root)
        })
        .max_by_key(|v| v.root.as_os_str().len());
    let id = Native.stat(&sub).unwrap().id;
    let mut sources =
        vec![watch(&d.0, None, &mut vec![d.0.clone(), sub.clone()].into_iter()).unwrap()];
    if let Some(v) = &volume
        && let Some(position) = journal_position(&v.root)
    {
        sources.push(watch(&v.root, Some(position), &mut std::iter::empty()).unwrap());
        let stale = Position {
            journal: position.journal ^ 1,
            ..position
        };
        assert!(watch(&v.root, Some(stale), &mut std::iter::empty()).is_err());
    }
    fs::write(sub.join("a"), "1").unwrap();
    for mut source in sources {
        let start = Instant::now();
        let mut out = Vec::new();
        while !out.contains(&Signal::Directory(id)) && !out.contains(&Signal::Path(sub.clone())) {
            assert!(start.elapsed() < Duration::from_secs(20), "{out:?}");
            source.poll(Duration::from_millis(50), &mut out).unwrap();
        }
    }
}

#[test]
fn process_and_system_counters() {
    let c = conditions();
    assert!(c.memory_total > c.memory_available && c.memory_available > 0);
    let u = usage();
    assert!(u.resident > 0 && u.peak_resident >= u.resident / 2);
    background(true);
    background(false);
}
