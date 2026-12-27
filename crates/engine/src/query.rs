//! Name queries: parsing, matching and ordering.
//!
//! A query is a list of terms that all have to match. Terms are plain text,
//! wildcards (`*.rs`), quoted phrases, or filters such as `ext:rs;toml`,
//! `size:>10mb`, `dm:2026-01..2026-03`, `folder:` and `regex:^a`. A leading
//! `!` negates text. Text containing a path separator matches the full path.
use crate::{
    fold::fold,
    glob::wildcard,
    governor::Job,
    index::{DEAD, Id, Index, ROOT},
    time,
};
use diskara_platform::flags;
use memchr::memmem;
use regex::{Regex, RegexBuilder};
use std::{cmp::Ordering, ops::Range, path::MAIN_SEPARATOR};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Invalid {
    Regex(String),
    Size(String),
    Date(String),
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Kinds {
    #[default]
    All,
    Files,
    Folders,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Options {
    pub case: bool,
    /// The text must be the complete name.
    pub whole: bool,
    /// The complete input is one regular expression.
    pub regex: bool,
    /// Exclude entries with the hidden or system attribute.
    pub skip_hidden: bool,
    pub kinds: Kinds,
}
enum Pattern {
    Text(String),
    Wildcard(String),
    Regex(Regex),
}
struct Term {
    pattern: Pattern,
    /// Original spelling when case matters.
    exact: Option<String>,
    path: bool,
    negated: bool,
}
pub struct Query {
    terms: Vec<Term>,
    extensions: Vec<String>,
    size: Range<u64>,
    modified: Range<u32>,
    created: Range<u32>,
    options: Options,
    /// Driving literal: every match contains it in the folded name.
    needle: Option<String>,
}

fn parse_size(s: &str) -> Option<u64> {
    let digits = s
        .find(|c: char| !c.is_ascii_digit() && c != '.' && c != ',')
        .unwrap_or(s.len());
    let (n, unit) = s.split_at(digits);
    let scale = match unit.trim() {
        "" | "b" => 0,
        "k" | "kb" => 10,
        "m" | "mb" => 20,
        "g" | "gb" => 30,
        "t" | "tb" => 40,
        _ => return None,
    };
    let n: f64 = n.replace(',', ".").parse().ok()?;
    Some((n * (1u64 << scale) as f64) as u64)
}
/// Parse `a..b`, `>a`, `>=a`, `<a`, `<=a` or a single value that covers
/// `point(value)`.
fn range<T: Copy + Ord>(
    s: &str,
    all: Range<T>,
    point: impl Fn(&str) -> Option<(T, T)>,
) -> Option<Range<T>> {
    if let Some((a, b)) = s.split_once("..") {
        let start = if a.is_empty() { all.start } else { point(a)?.0 };
        let end = if b.is_empty() { all.end } else { point(b)?.1 };
        return Some(start..end);
    }
    Some(if let Some(v) = s.strip_prefix(">=") {
        point(v)?.0..all.end
    } else if let Some(v) = s.strip_prefix('>') {
        point(v)?.1..all.end
    } else if let Some(v) = s.strip_prefix("<=") {
        all.start..point(v)?.1
    } else if let Some(v) = s.strip_prefix('<') {
        all.start..point(v)?.0
    } else {
        let (a, b) = point(s)?;
        a..b
    })
}
fn size_range(s: &str) -> Option<Range<u64>> {
    range(&s.to_lowercase(), 0..u64::MAX, |v| {
        let n = parse_size(v)?;
        Some((n, n.saturating_add(1)))
    })
}
fn date_range(s: &str) -> Option<Range<u32>> {
    let today = || time::day_start(time::today());
    let ago = |days: u32| Some(today().saturating_sub(days * 86_400)..u32::MAX);
    match s {
        "today" | "bugün" | "bugun" => ago(0),
        "week" | "hafta" => ago(7),
        "month" | "ay" => ago(30),
        "year" | "yıl" | "yil" => ago(365),
        _ => range(s, 0..u32::MAX, time::period),
    }
}
/// Split on spaces outside double quotes. The flag marks quoted tokens.
fn tokens(s: &str) -> Vec<(String, bool)> {
    let mut out = Vec::new();
    let (mut current, mut quoted, mut inside) = (String::new(), false, false);
    for c in s.chars().chain([' ']) {
        match c {
            '"' => {
                inside = !inside;
                quoted = true;
            }
            c if c.is_whitespace() && !inside => {
                if !current.is_empty() {
                    out.push((std::mem::take(&mut current), quoted));
                }
                quoted = false;
            }
            c => current.push(c),
        }
    }
    if !current.is_empty() {
        // Unbalanced quote: use what is there.
        out.push((current.trim_end().to_owned(), quoted));
    }
    out
}
fn build_regex(pattern: &str, case: bool) -> Result<Regex, Invalid> {
    RegexBuilder::new(pattern)
        .case_insensitive(!case)
        .size_limit(4 << 20)
        .dfa_size_limit(4 << 20)
        .build()
        .map_err(|_| Invalid::Regex(pattern.into()))
}

impl Query {
    pub fn parse(input: &str, options: Options) -> Result<Self, Invalid> {
        let mut q = Self {
            terms: Vec::new(),
            extensions: Vec::new(),
            size: 0..u64::MAX,
            modified: 0..u32::MAX,
            created: 0..u32::MAX,
            options,
            needle: None,
        };
        if options.regex {
            if !input.trim().is_empty() {
                q.terms.push(Term {
                    pattern: Pattern::Regex(build_regex(input.trim(), options.case)?),
                    exact: None,
                    path: false,
                    negated: false,
                });
            }
            return Ok(q);
        }
        for (token, quoted) in tokens(input) {
            if !quoted || token.contains(':') {
                let lower = token.to_lowercase();
                let filter = lower
                    .split_once(':')
                    .map(|(k, _)| (k, &token[k.len().min(token.len())..]));
                if let Some((key, value)) = filter
                    && let Some(value) = value.strip_prefix(':')
                {
                    match key {
                        "ext" | "uzantı" | "uzanti" => {
                            q.extensions.extend(
                                value
                                    .split([';', ','])
                                    .map(|e| fold(e.trim_start_matches(['*', '.'])))
                                    .filter(|e| !e.is_empty()),
                            );
                            continue;
                        }
                        "size" | "boyut" => {
                            q.size = size_range(value).ok_or(Invalid::Size(value.into()))?;
                            continue;
                        }
                        "dm" | "modified" => {
                            q.modified = date_range(value).ok_or(Invalid::Date(value.into()))?;
                            continue;
                        }
                        "dc" | "created" => {
                            q.created = date_range(value).ok_or(Invalid::Date(value.into()))?;
                            continue;
                        }
                        "file" | "folder" if value.is_empty() => {
                            q.options.kinds = if key == "file" {
                                Kinds::Files
                            } else {
                                Kinds::Folders
                            };
                            continue;
                        }
                        "regex" if !value.is_empty() => {
                            q.terms.push(Term {
                                pattern: Pattern::Regex(build_regex(value, options.case)?),
                                exact: None,
                                path: false,
                                negated: false,
                            });
                            continue;
                        }
                        "path" if !value.is_empty() => {
                            q.text(value, quoted, false, true);
                            continue;
                        }
                        _ => {}
                    }
                }
            }
            let (negated, body) = match token.strip_prefix('!') {
                Some(rest) if !quoted && !rest.is_empty() => (true, rest),
                _ => (false, token.as_str()),
            };
            let path = body.contains(['/', '\\']);
            q.text(body, quoted, negated, path);
        }
        q.needle = q.choose_needle();
        Ok(q)
    }
    fn text(&mut self, body: &str, quoted: bool, negated: bool, path: bool) {
        let body = if path {
            body.replace(['/', '\\'], std::path::MAIN_SEPARATOR_STR)
        } else {
            body.to_owned()
        };
        let pattern = if !quoted && body.contains(['*', '?']) {
            // Path patterns may match anywhere, names from start to end.
            Pattern::Wildcard(if path {
                format!("*{}*", fold(&body))
            } else {
                fold(&body)
            })
        } else {
            Pattern::Text(fold(&body))
        };
        self.terms.push(Term {
            pattern,
            exact: self.options.case.then_some(body),
            path,
            negated,
        });
    }
    /// The longest text that has to occur in the name of every match.
    fn choose_needle(&self) -> Option<String> {
        let literals = self
            .terms
            .iter()
            .filter(|t| !t.negated && !t.path)
            .filter_map(|t| match &t.pattern {
                Pattern::Text(s) => Some(s.as_str()),
                Pattern::Wildcard(s) => s.split(['*', '?']).max_by_key(|p| p.len()),
                Pattern::Regex(_) => None,
            });
        let best = literals.max_by_key(|s| s.len()).unwrap_or("");
        match &self.extensions[..] {
            [only] if only.len() + 1 > best.len() => Some(format!(".{only}")),
            _ => (!best.is_empty()).then(|| best.to_owned()),
        }
    }
    /// True when every entry matches.
    pub fn is_unfiltered(&self) -> bool {
        self.terms.is_empty() && !self.is_restricted()
    }
    fn is_restricted(&self) -> bool {
        !self.extensions.is_empty()
            || self.size != (0..u64::MAX)
            || self.modified != (0..u32::MAX)
            || self.created != (0..u32::MAX)
            || self.options.kinds != Kinds::All
            || self.options.skip_hidden
    }

    /// Test a single entry.
    pub fn matches(&self, x: &Index, id: Id) -> bool {
        self.accepts(x, id, &mut String::new())
    }
    fn accepts(&self, x: &Index, id: Id, buffer: &mut String) -> bool {
        let f = x.flags[id as usize];
        if f & DEAD != 0 {
            return false;
        }
        let dir = f & flags::DIR != 0;
        let o = &self.options;
        if (o.kinds == Kinds::Files && dir)
            || (o.kinds == Kinds::Folders && !dir)
            || (o.skip_hidden && f & (flags::HIDDEN | flags::SYSTEM) != 0)
        {
            return false;
        }
        if self.size != (0..u64::MAX) && (dir || !self.size.contains(&x.size(id))) {
            return false;
        }
        // The upper bound is inclusive at the saturation point.
        let within = |r: &Range<u32>, t: u32| *r == (0..u32::MAX) || r.contains(&t);
        if !within(&self.modified, x.modified(id)) || !within(&self.created, x.created(id)) {
            return false;
        }
        if self.terms.is_empty() && self.extensions.is_empty() {
            return true;
        }
        let name = x.folded_bytes(id);
        if !self.extensions.is_empty() {
            let Some(dot) = memchr::memrchr(b'.', &name) else {
                return false;
            };
            if dir
                || !self
                    .extensions
                    .iter()
                    .any(|e| e.as_bytes() == &name[dot + 1..])
            {
                return false;
            }
        }
        self.terms
            .iter()
            .all(|t| self.term(x, id, t, &name, buffer) != t.negated)
    }
    fn term(&self, x: &Index, id: Id, t: &Term, name: &[u8], buffer: &mut String) -> bool {
        if t.path {
            let Some(path) = x.path(id) else { return false };
            let path = path.to_string_lossy();
            let folded = fold(&path);
            return match &t.pattern {
                Pattern::Text(s) => {
                    folded.contains(s.as_str())
                        && t.exact.as_ref().is_none_or(|e| path.contains(e.as_str()))
                }
                Pattern::Wildcard(s) => {
                    wildcard(s, &folded)
                        && t.exact
                            .as_ref()
                            .is_none_or(|e| wildcard(&format!("*{e}*"), &path))
                }
                Pattern::Regex(r) => r.is_match(&path),
            };
        }
        let mut original = |test: &dyn Fn(&str) -> bool| {
            buffer.clear();
            x.write_name_to(id, buffer);
            test(buffer)
        };
        match &t.pattern {
            Pattern::Text(s) => {
                let found = if self.options.whole {
                    name == s.as_bytes()
                } else {
                    memmem::find(name, s.as_bytes()).is_some()
                };
                found
                    && t.exact
                        .as_ref()
                        .is_none_or(|e| original(&|s| s.contains(e.as_str())))
            }
            Pattern::Wildcard(s) => {
                std::str::from_utf8(name).is_ok_and(|n| wildcard(s, n))
                    && t.exact
                        .as_ref()
                        .is_none_or(|e| original(&|s| wildcard(e, s)))
            }
            Pattern::Regex(r) => original(&|s| r.is_match(s)),
        }
    }

    /// Entries below `scope` that match, in index order within each worker's
    /// range. Returns `None` when cancelled.
    pub fn search(
        &self,
        x: &Index,
        scope: Option<Id>,
        workers: usize,
        job: &Job,
    ) -> Option<Vec<Id>> {
        let slots = x.slots() as Id;
        let inside = scope.filter(|&s| s != ROOT).map(|s| Scope::new(x, s));
        let workers = if slots < 100_000 {
            1
        } else {
            workers.clamp(1, 32)
        };
        let step = slots.div_ceil(workers as u32).max(1);
        let ranges: Vec<Range<Id>> = (0..workers as u32)
            .map(|i| (i * step).max(1)..((i + 1).saturating_mul(step)).min(slots))
            .filter(|r| !r.is_empty())
            .collect();
        let run = |r: Range<Id>| self.search_range(x, r, inside.as_ref(), job);
        let parts: Vec<Vec<Id>> = if ranges.len() <= 1 {
            ranges.into_iter().map(run).collect()
        } else {
            std::thread::scope(|s| {
                let handles: Vec<_> = ranges
                    .into_iter()
                    .map(|r| {
                        let run = &run;
                        s.spawn(move || run(r))
                    })
                    .collect();
                handles
                    .into_iter()
                    .map(|h| h.join().unwrap_or_else(|e| std::panic::resume_unwind(e)))
                    .collect()
            })
        };
        if job.cancelled() {
            return None;
        }
        let mut out = parts.concat();
        if self.needle.is_some() {
            // Renamed directories are blanked in the shared buffer.
            let mut buffer = String::new();
            out.extend(x.renamed.keys().copied().filter(|&id| {
                self.accepts(x, id, &mut buffer)
                    && inside.as_ref().is_none_or(|s| s.contains(x, id))
            }));
        }
        Some(out)
    }
    fn search_range(&self, x: &Index, ids: Range<Id>, scope: Option<&Scope>, job: &Job) -> Vec<Id> {
        let mut out = Vec::new();
        let mut buffer = String::new();
        let mut keep = |id: Id| {
            if self.accepts(x, id, &mut buffer) && scope.is_none_or(|s| s.contains(x, id)) {
                out.push(id);
            }
        };
        let Some(needle) = &self.needle else {
            for (n, id) in ids.enumerate() {
                if n % 4096 == 0 && !job.proceed() {
                    break;
                }
                keep(id);
            }
            return out;
        };
        let finder = memmem::Finder::new(needle.as_bytes());
        let mut id = ids.start;
        let end = x.offsets[ids.end as usize] as usize;
        let mut at = x.offsets[ids.start as usize] as usize;
        let mut steps = 0u32;
        // Bounded windows keep cancellation responsive without matches.
        const WINDOW: usize = 1 << 20;
        while at < end {
            steps = steps.wrapping_add(1);
            if steps.is_multiple_of(1024) && !job.proceed() {
                break;
            }
            let stop = (at + WINDOW).min(end);
            let Some(found) = finder.find(&x.names[at..stop]) else {
                if stop == end || !job.proceed() {
                    break;
                }
                at = stop - (needle.len() - 1).min(stop - at - 1);
                continue;
            };
            let hit = at + found;
            id = locate(&x.offsets, id, hit);
            let next = x.offsets[id as usize + 1] as usize;
            if hit + needle.len() <= next {
                keep(id);
                at = next;
            } else {
                // The match crosses into the following name.
                at = hit + 1;
            }
        }
        out
    }
}
/// Entry whose span contains byte `at`, searching forward from `from`.
fn locate(offsets: &[u32], from: Id, at: usize) -> Id {
    let start = from as usize;
    let mut width = 1;
    while start + width < offsets.len() && offsets[start + width] as usize <= at {
        width *= 2;
    }
    let low = start + width / 2;
    let high = (start + width).min(offsets.len());
    (low + offsets[low..high].partition_point(|&o| o as usize <= at) - 1) as Id
}

/// Subtree membership with memoized directories.
struct Scope {
    /// 0 unknown, 1 inside, 2 outside.
    state: Vec<std::sync::atomic::AtomicU8>,
}
impl Scope {
    fn new(x: &Index, top: Id) -> Self {
        use std::sync::atomic::AtomicU8;
        let state: Vec<AtomicU8> = (0..x.slots()).map(|_| AtomicU8::new(0)).collect();
        state[ROOT as usize].store(2, std::sync::atomic::Ordering::Relaxed);
        state[top as usize].store(1, std::sync::atomic::Ordering::Relaxed);
        Self { state }
    }
    fn contains(&self, x: &Index, id: Id) -> bool {
        use std::sync::atomic::Ordering::Relaxed;
        let mut at = id;
        let mut depth = 0;
        let found = loop {
            match self.state[at as usize].load(Relaxed) {
                0 if depth < 4096 => {
                    at = x.parent(at);
                    depth += 1;
                }
                s => break s.max(1),
            }
        };
        let mut at = id;
        for _ in 0..depth {
            self.state[at as usize].store(found, Relaxed);
            at = x.parent(at);
        }
        found == 1
    }
}

/// An entry of one of several indexes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Hit(u64);
impl Hit {
    pub fn new(volume: u32, id: Id) -> Self {
        Self(u64::from(volume) << 32 | u64::from(id))
    }
    pub fn volume(self) -> usize {
        (self.0 >> 32) as usize
    }
    pub fn id(self) -> Id {
        self.0 as Id
    }
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Key {
    #[default]
    Name,
    Path,
    Size,
    Modified,
    Created,
}

fn prefix(name: &[u8]) -> u64 {
    let mut b = [0; 8];
    let n = name.len().min(8);
    b[..n].copy_from_slice(&name[..n]);
    u64::from_be_bytes(b)
}
/// Order hits. Ties fall back to the folded name and then to the hit itself.
pub fn sort(indexes: &[&Index], hits: &mut Vec<Hit>, key: Key, descending: bool, workers: usize) {
    let index = |h: Hit| indexes[h.volume()];
    let ranks = if key == Key::Path {
        folder_ranks(indexes, hits)
    } else {
        Default::default()
    };
    let rank = |h: Hit| -> u64 {
        let (x, id) = (index(h), h.id());
        match key {
            Key::Name => prefix(&x.folded_bytes(id)),
            Key::Path => ranks[&Hit::new(h.volume() as u32, x.parent(id))],
            Key::Size => x.size(id),
            Key::Modified => x.modified(id).into(),
            Key::Created => x.created(id).into(),
        }
    };
    let compare = |a: &(u64, Hit), b: &(u64, Hit)| -> Ordering {
        let main = a.0.cmp(&b.0);
        let main = if descending { main.reverse() } else { main };
        main.then_with(|| {
            let names = index(a.1)
                .folded_bytes(a.1.id())
                .cmp(&index(b.1).folded_bytes(b.1.id()));
            if descending && key == Key::Name {
                names.reverse()
            } else {
                names
            }
        })
        .then(a.1.cmp(&b.1))
    };
    let mut keyed: Vec<(u64, Hit)> = Vec::with_capacity(hits.len());
    if hits.len() < 50_000 || workers < 2 {
        keyed.extend(hits.iter().map(|&h| (rank(h), h)));
        keyed.sort_unstable_by(compare);
    } else {
        keyed.resize(hits.len(), (0, Hit(0)));
        let step = hits.len().div_ceil(workers);
        std::thread::scope(|s| {
            for (from, to) in hits.chunks(step).zip(keyed.chunks_mut(step)) {
                let (rank, compare) = (&rank, &compare);
                s.spawn(move || {
                    for (h, k) in from.iter().zip(to.iter_mut()) {
                        *k = (rank(*h), *h);
                    }
                    to.sort_unstable_by(compare);
                });
            }
        });
        // The stable sort recognizes the sorted runs and only merges them.
        keyed.sort_by(compare);
    }
    hits.clear();
    hits.extend(keyed.into_iter().map(|k| k.1));
}
fn folder_ranks(indexes: &[&Index], hits: &[Hit]) -> std::collections::HashMap<Hit, u64> {
    let mut folders: Vec<Hit> = hits
        .iter()
        .map(|h| Hit::new(h.volume() as u32, indexes[h.volume()].parent(h.id())))
        .collect();
    folders.sort_unstable();
    folders.dedup();
    let mut paths: Vec<(String, Hit)> = folders
        .into_iter()
        .map(|h| {
            let p = indexes[h.volume()].path(h.id()).unwrap_or_default();
            // Sort children directly after their parent.
            (
                fold(&p.to_string_lossy()).replace(MAIN_SEPARATOR, "\u{1}"),
                h,
            )
        })
        .collect();
    paths.sort_unstable();
    paths
        .into_iter()
        .enumerate()
        .map(|(i, (_, h))| (h, i as u64))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::index::tests::entry;
    use std::path::Path;

    fn build() -> Index {
        let root = if cfg!(windows) { r"C:\" } else { "/" };
        let mut x = Index::new(Path::new(root), 1);
        let mut dir = ROOT;
        for (i, (name, size, is_dir)) in [
            ("src", 0, true),
            ("Main.rs", 100, false),
            ("main.RS.bak", 5000, false),
            ("IŞIK listesi.txt", 2 << 20, false),
            ("photo 1.jpg", 3 << 30, false),
            ("sub", 0, true),
            ("rs", 1, false),
            ("ma", 1, false),
            ("in", 1, false),
        ]
        .into_iter()
        .enumerate()
        {
            let id = x
                .push(dir, &entry(name, i as u64 + 10, size, is_dir))
                .unwrap();
            if is_dir {
                dir = id;
            }
        }
        x
    }
    fn find_with(x: &Index, q: &str, o: Options) -> Vec<String> {
        let q = Query::parse(q, o).unwrap();
        let mut ids = q.search(x, None, 4, &Job::new()).unwrap();
        ids.sort_unstable();
        ids.into_iter().map(|i| x.name(i)).collect()
    }
    fn find(q: &str) -> Vec<String> {
        find_with(&build(), q, Options::default())
    }

    #[test]
    fn syntax() {
        assert_eq!(find("").len(), 9);
        assert_eq!(find("main"), ["Main.rs", "main.RS.bak"]);
        assert_eq!(find("ışık"), ["IŞIK listesi.txt"]);
        assert_eq!(find("LİST ISIK").len(), 0);
        assert_eq!(find("*.rs"), ["Main.rs"]);
        assert_eq!(find("ma*bak"), ["main.RS.bak"]);
        assert_eq!(find("ext:rs"), ["Main.rs"]);
        assert_eq!(find("ext:.JPG;txt"), ["IŞIK listesi.txt", "photo 1.jpg"]);
        assert_eq!(find("size:>1mb"), ["IŞIK listesi.txt", "photo 1.jpg"]);
        assert_eq!(find("size:1mb..2.5mb"), ["IŞIK listesi.txt"]);
        assert_eq!(find("size:<=100 file:").len(), 4);
        assert_eq!(find("folder:"), ["src", "sub"]);
        assert_eq!(find("main !bak"), ["Main.rs"]);
        assert_eq!(find("\"photo 1\""), ["photo 1.jpg"]);
        assert_eq!(find("regex:^m.*s$"), ["Main.rs"]);
        assert_eq!(find("sub/in"), ["in"]);
        assert_eq!(find("path:src photo"), ["photo 1.jpg"]);
        assert_eq!(find("dm:1970").len(), 9);
        assert_eq!(find("dm:>1970").len(), 0);
        for bad in ["size:x", "dm:20", "regex:("] {
            assert!(Query::parse(bad, Options::default()).is_err());
        }
    }
    #[test]
    fn options() {
        let x = build();
        let o = |f: fn(&mut Options)| {
            let mut o = Options::default();
            f(&mut o);
            o
        };
        assert_eq!(find_with(&x, "main", o(|o| o.case = true)), ["main.RS.bak"]);
        assert_eq!(find_with(&x, "*.rs", o(|o| o.case = true)), ["Main.rs"]);
        assert_eq!(find_with(&x, "RS", o(|o| o.whole = true)), ["rs"]);
        assert_eq!(
            find_with(&x, "^(ma|in)$", o(|o| o.regex = true)),
            ["ma", "in"]
        );
        assert_eq!(
            find_with(&x, "ma", o(|o| o.kinds = Kinds::Folders)),
            Vec::<String>::new()
        );
    }
    /// "ma" and "in" are neighbors, so the raw buffer contains "main" there.
    #[test]
    fn matches_never_span_two_names() {
        let mut x = build();
        assert_eq!(find_with(&x, "rsma", Options::default()).len(), 0);
        x.relocate(6, ROOT, "Renamed main");
        assert_eq!(
            find_with(&x, "main", Options::default()),
            ["Main.rs", "main.RS.bak", "Renamed main"]
        );
        assert_eq!(find_with(&x, "sub", Options::default()).len(), 0);
        x.remove(2);
        assert_eq!(find_with(&x, "main", Options::default()).len(), 2);
    }
    #[test]
    fn scope_parallel_and_naive_agree() {
        let mut x = Index::new(Path::new(if cfg!(windows) { r"C:\" } else { "/" }), 1);
        let mut dirs = vec![ROOT];
        for i in 0..120_000u32 {
            let parent = dirs[(i as usize * 7919) % dirs.len()];
            let dir = i % 10 == 0;
            let name = format!("{}{:x}.{}", if i % 3 == 0 { "File" } else { "x" }, i, i % 7);
            let id = x
                .push(parent, &entry(&name, i.into(), i.into(), dir))
                .unwrap();
            if dir {
                dirs.push(id);
            }
        }
        for text in ["file", "ab", "f", "e1.3", "zz", "*a*.5", "7"] {
            for scope in [None, Some(dirs[3])] {
                let q = Query::parse(text, Options::default()).unwrap();
                let mut fast = q.search(&x, scope, 6, &Job::new()).unwrap();
                fast.sort_unstable();
                let slow: Vec<Id> = (1..x.slots() as Id)
                    .filter(|&i| {
                        let name = fold(&x.name(i));
                        let hit = if text.contains('*') {
                            wildcard(text, &name)
                        } else {
                            name.contains(text)
                        };
                        hit && scope.is_none_or(|s| i != s && x.within(i, s) || i == s)
                    })
                    .collect();
                assert_eq!(fast, slow, "{text} {scope:?}");
            }
        }
        let job = Job::new();
        job.cancel();
        let q = Query::parse("", Options::default()).unwrap();
        assert!(q.search(&x, None, 6, &job).is_none());
        for key in [Key::Name, Key::Path, Key::Size, Key::Modified] {
            for descending in [false, true] {
                let mut a: Vec<Hit> = (1..x.slots() as Id).map(|i| Hit::new(0, i)).collect();
                let mut b = a.clone();
                b.reverse();
                sort(&[&x], &mut a, key, descending, 6);
                sort(&[&x], &mut b, key, descending, 1);
                assert!(a == b, "{key:?} {descending}");
                let names: Vec<_> = a.iter().map(|h| x.folded(h.id()).into_owned()).collect();
                if key == Key::Name {
                    assert!(names.is_sorted_by(|a, b| if descending { a >= b } else { a <= b }));
                }
            }
        }
    }
}
