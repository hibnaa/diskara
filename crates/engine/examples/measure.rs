//! Measurements on a real directory tree.
//! Usage: measure ROOT [WORKERS]
use diskara_engine::{
    governor::{Governor, Job, Limits, Priority},
    index::{Index, ROOT},
    persist,
    platform::{Native, journal_position, usage, volumes},
    query::{Hit, Key, Options, Query, sort},
    scan::{Context, Exclusions},
};
use std::{
    path::PathBuf,
    sync::RwLock,
    time::{Duration, Instant},
};

fn main() {
    let mut args = std::env::args().skip(1);
    let root = PathBuf::from(args.next().expect("directory"));
    let volume = volumes()
        .into_iter()
        .filter(|v| root.starts_with(&v.root))
        .max_by_key(|v| v.root.as_os_str().len());
    let governor = Governor::new(Limits {
        cpu_percent: 100,
        ..Default::default()
    });
    let medium = volume.as_ref().map(|v| v.medium);
    let workers = args.next().map_or(6, |w| w.parse().expect("worker count"));
    println!("medium {medium:?}, {workers} workers");
    let index = RwLock::new(Index::new(&root, volume.map_or(4096, |v| v.cluster)));
    let start = Instant::now();
    let report = Context {
        fs: &Native,
        index: &index,
        governor: &governor,
        exclusions: &Exclusions::default(),
        job: &Job::new(),
        priority: Priority::User,
        workers,
        memory: u64::MAX,
    }
    .scan(vec![ROOT]);
    let time = start.elapsed();
    let mut x = index.into_inner().unwrap();
    println!("scan {time:.2?} {report:?}");
    let t = Instant::now();
    x.seal();
    println!(
        "seal {:.0?}, {:.1} MiB, {:.1} bytes per entry, resident {:.1} MiB peak {:.1} MiB",
        t.elapsed(),
        x.memory() as f64 / 1048576.,
        x.memory() as f64 / x.len() as f64,
        usage().resident as f64 / 1048576.,
        usage().peak_resident as f64 / 1048576.,
    );
    let path = std::env::temp_dir().join("diskara-measure.dkx");
    let header = persist::Header {
        position: journal_position(&root),
        ..Default::default()
    };
    let t = Instant::now();
    let bytes = persist::save(&x, &header, &path).unwrap();
    println!(
        "save {:.0?} {:.1} MiB",
        t.elapsed(),
        bytes as f64 / 1048576.
    );
    drop(x);
    let t = Instant::now();
    let (x, _) = persist::load(&path).unwrap();
    println!("load {:.0?}", t.elapsed());
    std::fs::remove_file(&path).unwrap();

    for (name, text) in [
        ("everything", ""),
        ("one letter", "e"),
        ("common", "main"),
        ("rare", "kernel32"),
        ("absent", "zzqqxxyy"),
        ("extension", "ext:rs"),
        ("wildcard", "*test*.js"),
        ("regex", "regex:^[a-f0-9]{32}\\."),
        ("size filter", "size:>100mb"),
        ("path", "windows\\system32 dll"),
    ] {
        for workers in [1, 6] {
            let q = Query::parse(text, Options::default()).unwrap();
            let mut times = Vec::new();
            let mut found = Vec::new();
            let begin = Instant::now();
            while times.len() < 200 && (times.len() < 5 || begin.elapsed() < Duration::from_secs(1))
            {
                let t = Instant::now();
                found = q.search(&x, None, workers, &Job::new()).unwrap();
                times.push(t.elapsed());
            }
            times.sort_unstable();
            let p = |n: usize| times[(times.len() * n / 100).min(times.len() - 1)];
            let mut hits: Vec<Hit> = found.iter().map(|&i| Hit::new(0, i)).collect();
            let t = Instant::now();
            sort(&[&x], &mut hits, Key::Name, false, workers);
            println!(
                "{name:12} {workers} thr  hits {:8}  p50 {:9.2?} p95 {:9.2?} p99 {:9.2?}  sort {:9.2?}",
                found.len(),
                p(50),
                p(95),
                p(99),
                t.elapsed()
            );
        }
    }
}
