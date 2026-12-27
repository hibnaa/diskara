//! Synthetic index sizes and a comparison with SQLite.
//! Usage: diskara-bench index ENTRIES | sqlite ENTRIES
use diskara_engine::{
    governor::Job,
    index::{Id, Index, ROOT},
    persist,
    platform::{Entry, flags, usage},
    query::{Hit, Key, Options, Query, sort},
    usage::Usage,
};
use std::{
    path::Path,
    time::{Duration, Instant},
};

struct Random(u64);
impl Random {
    fn next(&mut self, n: usize) -> usize {
        // SplitMix64: repeatable and good enough for names and sizes.
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        ((z ^ (z >> 31)) % n as u64) as usize
    }
}
const WORDS: [&str; 24] = [
    "report", "main", "index", "Photo", "test", "module", "data", "config", "backup", "Fatura",
    "müzik", "ödev", "util", "core", "render", "image", "cache", "notes", "Proje", "build",
    "archive", "video", "session", "lib",
];
const TYPES: [&str; 12] = [
    "rs", "txt", "js", "dll", "png", "json", "h", "pdf", "mp4", "zip", "docx", "log",
];

/// About ten files per folder, names of 8 to 30 bytes.
fn synthetic(entries: usize) -> Index {
    let mut r = Random(42);
    let mut x = Index::new(Path::new(if cfg!(windows) { "X:\\" } else { "/x" }), 4096);
    let mut folders: Vec<Id> = vec![ROOT];
    for i in 1..entries {
        let folder = r.next(10) == 0;
        let (a, b) = (WORDS[r.next(24)], WORDS[r.next(24)]);
        let name = if folder {
            format!("{a}-{b}{}", r.next(1000))
        } else {
            format!("{a}_{b}{}.{}", r.next(100_000), TYPES[r.next(12)])
        };
        let size = if folder { 0 } else { 1u64 << r.next(26) };
        let e = Entry {
            name,
            id: i as u64,
            size,
            allocated: size.next_multiple_of(4096),
            created: 1_600_000_000 + r.next(100_000_000) as u32,
            modified: 1_600_000_000 + r.next(100_000_000) as u32,
            flags: if folder { flags::DIR } else { 0 },
        };
        // Recent folders are likelier parents, which makes the tree deep.
        let recent = folders.len().min(2000);
        let parent = folders[folders.len() - 1 - r.next(recent)];
        let id = x.push(parent, &e).expect("entry limit");
        if folder {
            folders.push(id);
        }
    }
    x.seal();
    x
}
fn mib(bytes: u64) -> f64 {
    bytes as f64 / 1048576.
}
fn percentiles(mut run: impl FnMut() -> usize) -> String {
    let mut times = Vec::new();
    let begin = Instant::now();
    let mut found = 0;
    while times.len() < 200 && (times.len() < 5 || begin.elapsed() < Duration::from_millis(800)) {
        let t = Instant::now();
        found = run();
        times.push(t.elapsed().as_secs_f64() * 1000.);
    }
    times.sort_unstable_by(f64::total_cmp);
    let p = |n: usize| times[(times.len() * n / 100).min(times.len() - 1)];
    format!(
        "{found:9} hits  p50 {:8.3}  p95 {:8.3}  p99 {:8.3} ms  n={}",
        p(50),
        p(95),
        p(99),
        times.len()
    )
}

fn index(entries: usize) {
    let t = Instant::now();
    let x = synthetic(entries);
    println!(
        "{entries} entries built in {:.2?}, {:.1} MiB, {:.1} B/entry, peak {:.1} MiB",
        t.elapsed(),
        mib(x.memory()),
        x.memory() as f64 / entries as f64,
        mib(usage().peak_resident)
    );
    let path = std::env::temp_dir().join(format!("diskara-bench-{}.dkx", std::process::id()));
    let t = Instant::now();
    let bytes = persist::save(&x, &persist::Header::default(), &path).unwrap();
    print!("save {:.0?} {:.1} MiB", t.elapsed(), mib(bytes));
    drop(x);
    let t = Instant::now();
    let (x, _) = persist::load(&path).unwrap();
    println!(", load {:.0?}", t.elapsed());
    std::fs::remove_file(&path).unwrap();
    for text in [
        "main",
        "photo_backup777",
        "zzqqxx",
        "ext:pdf",
        "*test*.js",
        "e",
    ] {
        let q = Query::parse(text, Options::default()).unwrap();
        let line = percentiles(|| q.search(&x, None, 6, &Job::new()).unwrap().len());
        println!("{text:16} {line}");
    }
    let q = Query::parse("main", Options::default()).unwrap();
    let found = q.search(&x, None, 6, &Job::new()).unwrap();
    let mut hits: Vec<Hit> = found.iter().map(|&i| Hit::new(0, i)).collect();
    let t = Instant::now();
    sort(&[&x], &mut hits, Key::Name, false, 6);
    println!("sort {} by name {:.1?}", hits.len(), t.elapsed());
    let t = Instant::now();
    let u = Usage::new(&x, ROOT, None);
    println!(
        "usage analysis {:.0?}, {} types",
        t.elapsed(),
        u.extensions.len()
    );
    println!("resident {:.1} MiB", mib(usage().resident));
}

fn sqlite(entries: usize) -> rusqlite::Result<()> {
    let x = synthetic(entries);
    let path = std::env::temp_dir().join(format!("diskara-bench-{}.db", std::process::id()));
    {
        let mut db = rusqlite::Connection::open(&path)?;
        db.execute_batch(
            "PRAGMA journal_mode=WAL; PRAGMA synchronous=NORMAL; PRAGMA cache_size=-262144;
             PRAGMA mmap_size=2147483648;
             CREATE TABLE f(id INTEGER PRIMARY KEY, parent INT, name TEXT, size INT, allocated INT,
                            modified INT, created INT, flags INT);",
        )?;
        let t = Instant::now();
        let tx = db.transaction()?;
        {
            let mut insert = tx.prepare("INSERT INTO f VALUES(?,?,?,?,?,?,?,?)")?;
            for id in 1..x.slots() as Id {
                let folded = x.folded(id);
                insert.execute(rusqlite::params![
                    id,
                    x.parent(id),
                    folded.as_ref(),
                    x.size(id),
                    x.allocated(id),
                    x.modified(id),
                    x.created(id),
                    x.flags(id)
                ])?;
            }
        }
        tx.commit()?;
        println!("sqlite insert {:.2?}", t.elapsed());
        db.execute_batch("PRAGMA wal_checkpoint(TRUNCATE);")?;
        let size = std::fs::metadata(&path).unwrap().len();
        println!("table {:.1} MiB", mib(size));
        for (name, sql) in [
            ("instr main", "SELECT id FROM f WHERE instr(name,'main')>0"),
            (
                "instr absent",
                "SELECT id FROM f WHERE instr(name,'zzqqxx')>0",
            ),
        ] {
            let mut q = db.prepare(sql)?;
            let line = percentiles(|| q.query_map([], |r| r.get::<_, i64>(0)).unwrap().count());
            println!("{name:16} {line}");
        }
        let t = Instant::now();
        db.execute_batch(
            "CREATE VIRTUAL TABLE t USING fts5(name, content='f', content_rowid='id',
                 tokenize='trigram', detail='none');
             INSERT INTO t(rowid,name) SELECT id,name FROM f;
             PRAGMA wal_checkpoint(TRUNCATE);",
        )?;
        let total = std::fs::metadata(&path).unwrap().len();
        println!(
            "trigram index {:.2?}, +{:.1} MiB",
            t.elapsed(),
            mib(total - size)
        );
        for text in ["main", "photo_backup777", "zzqqxx"] {
            let mut q = db.prepare("SELECT rowid FROM t WHERE name LIKE ?")?;
            let like = format!("%{text}%");
            let line = percentiles(|| {
                q.query_map([&like], |r| r.get::<_, i64>(0))
                    .unwrap()
                    .count()
            });
            println!("trigram {text:8} {line}");
        }
        println!("resident {:.1} MiB", mib(usage().resident));
    }
    for suffix in ["", "-wal", "-shm"] {
        let _ = std::fs::remove_file(format!("{}{suffix}", path.display()));
    }
    Ok(())
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let entries = args
        .get(2)
        .and_then(|s| s.parse().ok())
        .unwrap_or(1_000_000);
    match args.get(1).map(String::as_str) {
        Some("sqlite") => sqlite(entries).unwrap(),
        _ => index(entries),
    }
}
