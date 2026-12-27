//! Content search throughput and usage analysis of a real folder.
//! Usage: content FOLDER TEXT [RUNS]
use diskara_engine::{
    catalog::scan_folder,
    content::{Found, Request, search},
    governor::{Governor, Job, Limits},
    index::ROOT,
    platform::{Medium, usage},
    scan::Exclusions,
    usage::Usage,
};
use std::{path::Path, sync::Mutex, time::Instant};

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let [_, folder, text, ..] = &args[..] else {
        panic!("folder and text")
    };
    let runs = args.get(3).map_or(3, |n| n.parse().unwrap());
    let rules = Exclusions::default();
    for percent in [50, 100] {
        let governor = Governor::new(Limits {
            cpu_percent: percent,
            ..Default::default()
        });
        let t = Instant::now();
        let (store, report) = scan_folder(Path::new(folder), None, &governor, &rules, &Job::new());
        println!("scan {:.2?}, {} entries", t.elapsed(), report.entries);
        for gitignore in [true, false] {
            let request = Request {
                text: text.clone(),
                gitignore,
                ..Default::default()
            };
            for run in 0..runs {
                let found = Mutex::new(Found::default());
                let (job, before) = (Job::new(), usage());
                let t = Instant::now();
                search(
                    store.shared(),
                    ROOT,
                    &request,
                    Medium::Nvme,
                    &governor,
                    &job,
                    &found,
                )
                .unwrap();
                let (s, after) = (t.elapsed().as_secs_f64(), usage());
                let f = found.into_inner().unwrap();
                let read = (after.read - before.read) as f64 / 1e6;
                println!(
                    "cpu {percent}% gitignore {gitignore} run {run}: {s:.3} s, {:.0} MB, {:.0} MB/s, \
                     {} files, {} lines, {} binary, {} failed, peak {} MiB",
                    read,
                    read / s,
                    f.searched,
                    f.lines,
                    f.binary,
                    f.failed,
                    after.peak_resident >> 20
                );
            }
        }
        let t = Instant::now();
        let u = Usage::new(&store.index(), ROOT, None);
        println!("usage {:.1?}, {} types", t.elapsed(), u.extensions.len());
    }
}
