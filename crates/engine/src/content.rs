//! Streaming text search over files chosen from an [`Index`].
//!
//! Files are read in bounded blocks through buffered I/O. Memory mapping was
//! rejected because another process truncating a mapped file would end this
//! one. Matches are delivered per file while the search is running.
use crate::{
    fold::fold_char,
    governor::{Governor, Job, Priority, lock},
    ignore::Rules,
    index::{Children, Id, Index, ROOT},
    query::Invalid,
    scan::{Exclusions, read},
    text::{Decoder, Encoding, detect},
};
use diskara_platform::{Medium, background, flags, open_sequential};
use memchr::{memchr, memchr_iter, memrchr};
use regex::bytes::{Regex, RegexBuilder};
use std::{
    collections::HashMap,
    io::{self, Read, Seek, SeekFrom},
    path::{Path, PathBuf},
    sync::{
        Mutex, RwLock,
        atomic::{AtomicUsize, Ordering::Relaxed},
    },
};

#[derive(Clone, Debug, PartialEq)]
pub struct Request {
    pub text: String,
    pub regex: bool,
    pub case: bool,
    pub whole_word: bool,
    /// Lower-case extensions without dot. Empty searches all text files.
    pub extensions: Vec<String>,
    pub gitignore: bool,
    pub skip_hidden: bool,
    pub exclusions: Exclusions,
    /// Zero means no limit.
    pub max_file_size: u64,
    pub encoding: Encoding,
}
impl Default for Request {
    fn default() -> Self {
        Self {
            text: String::new(),
            regex: false,
            case: false,
            whole_word: false,
            extensions: Vec::new(),
            gitignore: true,
            skip_hidden: false,
            exclusions: Exclusions::default(),
            max_file_size: 0,
            encoding: Encoding::Auto,
        }
    }
}
/// Bounds that keep results within a fixed amount of memory.
pub const MAX_LINES: usize = 100_000;
pub const MAX_LINES_PER_FILE: usize = 1_000;
const SNIPPET: usize = 240;
const BLOCK: usize = 256 * 1024;
/// A single line longer than this is searched in pieces.
const MAX_LINE: usize = 4 << 20;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Line {
    /// One-based.
    pub number: u64,
    /// Byte offset of the line in the decoded text.
    pub offset: u64,
    pub text: Box<str>,
    /// Highlights as byte ranges of `text`.
    pub ranges: Box<[(u32, u32)]>,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileMatches {
    pub path: PathBuf,
    pub encoding: Encoding,
    pub lines: Vec<Line>,
}
#[derive(Default, Debug)]
pub struct Found {
    pub files: Vec<FileMatches>,
    pub lines: usize,
    pub searched: u64,
    pub binary: u64,
    pub failed: u64,
    /// A result limit was reached.
    pub truncated: bool,
}

/// Formats that never contain searchable text. An explicit extension filter
/// overrides this list. Everything else is decided by content.
const BINARY: &str = " 7z a aac avi avif bin blend bmp br bz2 cab cat class dat db dds \
    deb dll dmg docx dylib eot exe exp fbx flac gif glb gz heic ico icns idb ilk img iso jar jpeg jpg \
    lib lz4 m4a m4v mkv mov mp3 mp4 mpeg mpg msi msix mui mum nupkg o obj odt ogg opus otf pak pch pcm \
    pdb pdf png pptx psd pyc pyd rar rlib rmeta rpm so sqlite sys tar tga tif tiff ttf uasset vhd vhdx \
    wasm wav webm webp winmd wma wmv woff woff2 xlsx xz zip zst ";

/// Compiled pattern shared by all workers.
pub struct Matcher {
    regex: Regex,
    whole_word: bool,
}
impl Matcher {
    pub fn new(r: &Request) -> Result<Self, Invalid> {
        let pattern = if r.regex {
            r.text.clone()
        } else if r.case {
            regex::escape(&r.text)
        } else {
            // The same letters as in name search are considered equal.
            let mut p = String::new();
            let mut folded = String::new();
            for c in r.text.chars() {
                folded.clear();
                fold_char(c, &mut folded);
                if folded == "i" {
                    p.push_str("[iIıİ]");
                } else {
                    p.push_str(&regex::escape(c.encode_utf8(&mut [0; 4])));
                }
            }
            p
        };
        let regex = RegexBuilder::new(&pattern)
            .case_insensitive(!r.case)
            .multi_line(true)
            .crlf(true)
            .size_limit(8 << 20)
            .dfa_size_limit(8 << 20)
            .build()
            .map_err(|_| Invalid::Regex(r.text.clone()))?;
        Ok(Self {
            regex,
            whole_word: r.whole_word,
        })
    }
    /// Next nonempty match at or after `from`.
    fn find(&self, text: &[u8], mut from: usize) -> Option<(usize, usize)> {
        while from <= text.len() {
            let m = self.regex.find_at(text, from)?;
            let word = |c: Option<char>| c.is_some_and(|c| c.is_alphanumeric() || c == '_');
            let bounded = || {
                let before = text[..m.start()].utf8_chunks().last();
                let before = before.and_then(|c| {
                    if c.invalid().is_empty() {
                        c.valid().chars().next_back()
                    } else {
                        None
                    }
                });
                let end = (m.end() + 4).min(text.len());
                let after = text[m.end()..end].utf8_chunks().next();
                !word(before) && !word(after.and_then(|c| c.valid().chars().next()))
            };
            if !m.is_empty()
                && (!self.whole_word || self.bounded_fast(text, m.start(), m.end(), bounded))
            {
                return Some((m.start(), m.end()));
            }
            from = if m.is_empty() {
                m.end() + 1
            } else {
                m.start() + 1
            };
            while from < text.len() && text[from] & 0xc0 == 0x80 {
                from += 1;
            }
        }
        None
    }
    /// ASCII neighbors decide without decoding.
    fn bounded_fast(&self, text: &[u8], start: usize, end: usize, slow: impl Fn() -> bool) -> bool {
        let before = start.checked_sub(1).map(|i| text[i]);
        let after = text.get(end).copied();
        if before.is_none_or(|b| b.is_ascii()) && after.is_none_or(|b| b.is_ascii()) {
            let word = |b: Option<u8>| b.is_some_and(|b| b.is_ascii_alphanumeric() || b == b'_');
            return !word(before) && !word(after);
        }
        slow()
    }
}

/// Files worth opening, in directory order so that neighbors on disk are read
/// together. Ignore files are read here, before their directories.
pub fn candidates(index: &RwLock<Index>, scope: Id, r: &Request, job: &Job) -> Vec<(Id, u64)> {
    let sources: Vec<(Id, PathBuf)> = if r.gitignore {
        let x = read(index);
        (1..x.slots() as Id)
            .filter(|&i| x.alive(i) && !x.is_dir(i) && &*x.folded_bytes(i) == b".gitignore")
            .filter(|&i| x.within(i, scope) || x.within(scope, x.parent(i)))
            .filter_map(|i| Some((x.parent(i), x.path(i)?)))
            .collect()
    } else {
        Vec::new()
    };
    let mut rules: HashMap<Id, Rules> = HashMap::new();
    for (dir, path) in sources {
        if !job.proceed() {
            return Vec::new();
        }
        let mut text = Vec::new();
        let source = open_sequential(&path).map(|f| f.take(1 << 20).read_to_end(&mut text));
        if source.is_ok() {
            let parsed = Rules::parse(&String::from_utf8_lossy(&text));
            if !parsed.is_empty() {
                rules.insert(dir, parsed);
            }
        }
    }

    let x = read(index);
    let tree = Children::new(&x);
    let mut out = Vec::new();
    // Rule files above the current directory with the path relative to each.
    struct Level {
        dir: Id,
        rules: Vec<(Id, String)>,
    }
    let mut top = Vec::new();
    let mut above = Vec::new();
    if x.chain(scope, &mut above).is_none() {
        return out;
    }
    let mut prefix = String::new();
    for &dir in &above {
        // `above` starts at the scope itself.
        if rules.contains_key(&dir) {
            top.push((dir, prefix.clone()));
        }
        prefix = format!("{}/{prefix}", x.name(dir));
    }
    if rules.contains_key(&ROOT) {
        top.push((ROOT, prefix));
    }
    top.reverse();
    let mut stack = vec![Level {
        dir: scope,
        rules: top,
    }];
    let mut name = String::new();
    while let Some(level) = stack.pop() {
        if !job.proceed() {
            return Vec::new();
        }
        let path = if r.exclusions == Exclusions::default() {
            None
        } else {
            x.path(level.dir)
        };
        for &child in tree.of(level.dir) {
            let f = x.flags(child);
            let dir = f & flags::DIR != 0;
            if f & (flags::LINK | flags::OFFLINE) != 0
                || (r.skip_hidden && f & (flags::HIDDEN | flags::SYSTEM) != 0)
            {
                continue;
            }
            if !dir {
                let size = x.size(child);
                if size == 0 || (r.max_file_size > 0 && size > r.max_file_size) {
                    continue;
                }
                let folded = x.folded_bytes(child);
                let extension = memrchr(b'.', &folded).map_or(&b""[..], |i| &folded[i + 1..]);
                let wanted = if r.extensions.is_empty() {
                    let padded = [b" ", extension, b" "].concat();
                    extension.is_empty()
                        || memchr::memmem::find(BINARY.as_bytes(), &padded).is_none()
                } else {
                    r.extensions.iter().any(|e| e.as_bytes() == extension)
                };
                if !wanted {
                    continue;
                }
            }
            if !level.rules.is_empty() || path.is_some() {
                name.clear();
                x.write_name_to(child, &mut name);
                if r.gitignore && dir && name == ".git" {
                    continue;
                }
                let decision = level
                    .rules
                    .iter()
                    .rev()
                    .find_map(|(at, prefix)| rules[at].decide(&format!("{prefix}{name}"), dir));
                if decision == Some(true)
                    || path
                        .as_ref()
                        .is_some_and(|p| dir && r.exclusions.matches(p, &name))
                {
                    continue;
                }
            }
            if !dir {
                out.push((child, x.file_id(child)));
                continue;
            }
            let mut below: Vec<(Id, String)> = level
                .rules
                .iter()
                .map(|(at, prefix)| (*at, format!("{prefix}{name}/")))
                .collect();
            if rules.contains_key(&child) {
                below.push((child, String::new()));
            }
            stack.push(Level {
                dir: child,
                rules: below,
            });
        }
    }
    out
}

/// Search all candidates below `scope`. `found` grows while this runs.
pub fn search(
    index: &RwLock<Index>,
    scope: Id,
    request: &Request,
    medium: Medium,
    governor: &Governor,
    job: &Job,
    found: &Mutex<Found>,
) -> Result<(), Invalid> {
    let matcher = Matcher::new(request)?;
    if request.text.is_empty() {
        return Ok(());
    }
    let mut files = candidates(index, scope, request, job);
    if medium == Medium::Rotational {
        // File identities approximate the order on disk.
        files.sort_unstable_by_key(|f| f.1);
    }
    // Several volumes may be searched one after another in the same job.
    job.set_total(job.done() + files.len() as u64);
    let next = AtomicUsize::new(0);
    let work = || {
        let mut scratch = Scratch::default();
        while job.proceed() {
            let Some(&(id, _)) = files.get(next.fetch_add(1, Relaxed)) else {
                break;
            };
            let Some(path) = read(index).path(id) else {
                continue;
            };
            let result = {
                let _slot = governor.enter(Priority::User);
                search_file(
                    &path,
                    request.encoding,
                    &matcher,
                    &mut scratch,
                    governor,
                    job,
                )
            };
            let mut all = lock(found);
            all.searched += 1;
            match result {
                Ok(Some((encoding, lines))) if !lines.is_empty() => {
                    all.truncated |= lines.len() >= MAX_LINES_PER_FILE;
                    all.lines += lines.len();
                    all.files.push(FileMatches {
                        path,
                        encoding,
                        lines,
                    });
                    if all.lines >= MAX_LINES {
                        all.truncated = true;
                        next.store(files.len(), Relaxed);
                    }
                }
                Ok(Some(_)) => {}
                Ok(None) => all.binary += 1,
                // Deleted, locked or unreadable files do not end the search.
                Err(_) => all.failed += 1,
            }
            drop(all);
            job.advance(1, 0);
        }
    };
    std::thread::scope(|s| {
        for i in 1..governor.workers(medium) {
            let spawned = std::thread::Builder::new()
                .name(format!("content-{i}"))
                .spawn_scoped(s, work);
            if spawned.is_err() {
                break;
            }
        }
        work();
    });
    Ok(())
}
/// Run `work` with background priority on the current thread.
pub fn quietly<T>(work: impl FnOnce() -> T) -> T {
    background(true);
    let value = work();
    background(false);
    value
}

#[derive(Default)]
struct Scratch {
    input: Vec<u8>,
    text: Vec<u8>,
}
type FileResult = io::Result<Option<(Encoding, Vec<Line>)>>;
fn read_full(f: &mut impl Read, buffer: &mut [u8]) -> io::Result<usize> {
    let mut n = 0;
    while n < buffer.len() {
        match f.read(&mut buffer[n..]) {
            Ok(0) => break,
            Ok(m) => n += m,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
    Ok(n)
}
fn search_file(
    path: &Path,
    encoding: Encoding,
    matcher: &Matcher,
    scratch: &mut Scratch,
    governor: &Governor,
    job: &Job,
) -> FileResult {
    let mut file = open_sequential(path)?;
    let Scratch { input, text } = scratch;
    input.resize(BLOCK, 0);
    text.clear();
    let mut n = read_full(&mut file, input)?;
    governor.io(n as u64);
    job.advance(0, n as u64);
    let Some((detected, mark)) = detect(&input[..n], n < BLOCK) else {
        return Ok(None);
    };
    // A byte order mark is stronger evidence than the user's setting.
    let encoding = if encoding == Encoding::Auto || mark > 0 {
        detected
    } else {
        encoding
    };
    let wide = matches!(encoding, Encoding::Utf16Le | Encoding::Utf16Be);
    let mut decoder = Decoder::new(encoding);
    let mut skip = mark;
    let mut lines = Vec::new();
    let (mut number, mut offset) = (1u64, 0u64);
    loop {
        let last = n < BLOCK;
        let block = &input[skip..n];
        if !wide && skip == 0 && number > 1 && memchr(0, block).is_some() {
            // Text at the start, binary data later: keep what was found.
            return Ok(Some((encoding, lines)));
        }
        skip = 0;
        decoder.push(block, text);
        let end = if last {
            text.len()
        } else {
            match memrchr(b'\n', text) {
                Some(i) => i + 1,
                None if text.len() >= MAX_LINE => text.len(),
                None => 0,
            }
        };
        if end > 0 {
            collect(&text[..end], matcher, &mut number, offset, &mut lines);
            offset += end as u64;
            text.copy_within(end.., 0);
            text.truncate(text.len() - end);
        }
        if last || lines.len() >= MAX_LINES_PER_FILE || !job.proceed() {
            break;
        }
        n = read_full(&mut file, input)?;
        governor.io(n as u64);
        job.advance(0, n as u64);
    }
    if text.capacity() > 4 * MAX_LINE {
        *text = Vec::new();
    }
    Ok(Some((encoding, lines)))
}

fn collect(text: &[u8], matcher: &Matcher, number: &mut u64, offset: u64, out: &mut Vec<Line>) {
    let (mut from, mut counted) = (0, 0);
    let mut ranges: Vec<(usize, usize)> = Vec::new();
    while out.len() < MAX_LINES_PER_FILE
        && let Some((start, end)) = matcher.find(text, from)
    {
        let line_start = memrchr(b'\n', &text[..start]).map_or(0, |i| i + 1);
        let line_end = memchr(b'\n', &text[start..]).map_or(text.len(), |i| start + i);
        *number += memchr_iter(b'\n', &text[counted..line_start]).count() as u64;
        counted = line_start;
        ranges.clear();
        ranges.push((start, end.min(line_end)));
        // Remaining matches of the same line.
        while ranges.len() < 64
            && let Some((a, b)) = matcher.find(&text[..line_end], ranges.last().unwrap().1)
        {
            ranges.push((a, b));
        }
        let (snippet, marks) = snippet(&text[line_start..line_end], line_start, &ranges);
        out.push(Line {
            number: *number,
            offset: offset + line_start as u64,
            text: snippet,
            ranges: marks,
        });
        from = line_end + 1;
        if from > text.len() {
            break;
        }
    }
    *number += memchr_iter(b'\n', &text[counted..]).count() as u64;
}
fn boundary(b: &[u8], mut i: usize) -> usize {
    while i < b.len() && b[i] & 0xc0 == 0x80 {
        i += 1;
    }
    i.min(b.len())
}
/// Printable part of a line around its first match.
fn snippet(line: &[u8], base: usize, ranges: &[(usize, usize)]) -> (Box<str>, Box<[(u32, u32)]>) {
    let first = ranges[0].0 - base;
    let indent = line
        .iter()
        .take_while(|b| b.is_ascii_whitespace())
        .count()
        .min(first);
    let start = if first - indent > SNIPPET / 2 {
        boundary(line, first - SNIPPET / 3)
    } else {
        indent
    };
    let end = boundary(line, (start + SNIPPET).min(line.len()));
    let mut text = String::with_capacity(end - start + 6);
    if start > indent {
        text.push('…');
    }
    let mut marks = Vec::new();
    let mut at = start;
    for &(a, b) in ranges {
        let (a, b) = ((a - base).clamp(at, end), (b - base).clamp(at, end));
        if a >= b {
            continue;
        }
        clean(&line[at..a], &mut text);
        let from = text.len() as u32;
        clean(&line[a..b], &mut text);
        marks.push((from, text.len() as u32));
        at = b;
    }
    clean(&line[at..end], &mut text);
    if end < line.len() {
        text.push('…');
    }
    (text.trim_end().into(), marks.into())
}
fn clean(bytes: &[u8], out: &mut String) {
    for c in String::from_utf8_lossy(bytes).chars() {
        match c {
            '\t' => out.push_str("  "),
            '\r' => {}
            c if c.is_control() => out.push('\u{fffd}'),
            c => out.push(c),
        }
    }
}

/// Lines around a match, read again from the file.
pub fn preview(
    path: &Path,
    encoding: Encoding,
    line: &Line,
    context: usize,
) -> io::Result<Vec<(u64, String)>> {
    let mut file = open_sequential(path)?;
    let mut lines = std::collections::VecDeque::new();
    let last = line.number + context as u64;
    let mut input = vec![0; BLOCK];
    let mut text = Vec::new();
    let mut number;
    let mut decoder = Decoder::new(encoding);
    if encoding == Encoding::Utf8 {
        // Seek close to the match. Offsets do not count a byte order mark.
        let mut head = [0; 3];
        let n = read_full(&mut file, &mut head)?;
        let mark = if head[..n] == [0xef, 0xbb, 0xbf] {
            3
        } else {
            0
        };
        let start = line.offset.saturating_sub(128 * 1024);
        file.seek(SeekFrom::Start(start + mark))?;
        let mut before = vec![0; (line.offset - start) as usize];
        let n = read_full(&mut file, &mut before)?;
        if n < before.len() {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        number = line.number - memchr_iter(b'\n', &before).count() as u64;
        text = before;
        if start > 0 {
            // The first piece may start in the middle of a line.
            let cut = memchr(b'\n', &text).map_or(text.len(), |i| i + 1);
            if cut > 0 && cut < text.len() {
                number += 1;
            }
            text.drain(..cut);
        }
    } else {
        number = 1;
    }
    let mut budget = 64 * 1024 * 1024usize;
    loop {
        let n = read_full(&mut file, &mut input)?;
        let mut block = &input[..n];
        if number == 1 && text.is_empty() && encoding != Encoding::Utf8 {
            let mark = detect(block, false).map_or(0, |d| d.1);
            block = &block[mark..];
        }
        decoder.push(block, &mut text);
        let mut at = 0;
        while number <= last {
            let end = match memchr(b'\n', &text[at..]) {
                Some(i) => at + i,
                None if n < BLOCK || text.len() - at >= MAX_LINE => text.len(),
                None => break,
            };
            if at >= text.len() {
                break;
            }
            if number + context as u64 >= line.number {
                let shown = &text[at..boundary(&text, end.min(at + 2000)).min(end)];
                let mut s = String::new();
                clean(shown, &mut s);
                lines.push_back((number, s));
            }
            at = (end + 1).min(text.len());
            number += 1;
        }
        text.drain(..at);
        budget = budget.saturating_sub(n);
        if n < BLOCK || number > last || budget == 0 {
            return Ok(lines.into());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{index::ROOT, scan::Context};
    use diskara_platform::Native;
    use std::fs;

    struct Tree {
        dir: PathBuf,
        index: RwLock<Index>,
        governor: Governor,
    }
    impl Tree {
        fn new(name: &str, files: &[(&str, &[u8])]) -> Self {
            let dir =
                std::env::temp_dir().join(format!("diskara-content-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&dir);
            for (path, data) in files {
                let p = dir.join(path);
                fs::create_dir_all(p.parent().unwrap()).unwrap();
                fs::write(p, data).unwrap();
            }
            let index = RwLock::new(Index::new(&dir, 1));
            let governor = Governor::default();
            Context {
                fs: &Native,
                index: &index,
                governor: &governor,
                exclusions: &Exclusions::default(),
                job: &Job::new(),
                priority: Priority::User,
                workers: 2,
                memory: u64::MAX,
            }
            .scan(vec![ROOT]);
            Self {
                dir,
                index,
                governor,
            }
        }
        fn run(&self, r: &Request) -> Found {
            let found = Mutex::new(Found::default());
            search(
                &self.index,
                ROOT,
                r,
                Medium::Solid,
                &self.governor,
                &Job::new(),
                &found,
            )
            .unwrap();
            let mut f = found.into_inner().unwrap();
            f.files.sort_by(|a, b| a.path.cmp(&b.path));
            f
        }
        fn names(&self, r: &Request) -> Vec<String> {
            self.run(r)
                .files
                .iter()
                .map(|f| {
                    f.path
                        .strip_prefix(&self.dir)
                        .unwrap()
                        .to_string_lossy()
                        .replace('\\', "/")
                })
                .collect()
        }
    }
    impl Drop for Tree {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.dir);
        }
    }
    fn request(text: &str) -> Request {
        Request {
            text: text.into(),
            ..Default::default()
        }
    }

    #[test]
    fn modes_encodings_and_snippets() {
        let wide: Vec<u8> = "\u{feff}ilk\r\nIŞIK burada\r\n"
            .encode_utf16()
            .flat_map(u16::to_le_bytes)
            .collect();
        let t = Tree::new(
            "modes",
            &[
                ("a.txt", b"one\ntwo foo food\n\tthree Foo\n"),
                ("legacy.txt", b"\xfd\xfe\xfdk ve \xddstanbul\n"),
                ("utf16.txt", &wide),
                ("bin.dat2", b"foo\0\x01\x02foo"),
                ("photo.jpg", b"foo"),
            ],
        );
        let f = t.run(&request("foo"));
        assert_eq!((f.files.len(), f.lines, f.binary), (1, 2, 1));
        let lines = &f.files[0].lines;
        assert_eq!((lines[0].number, lines[0].offset), (2, 4));
        assert_eq!(&*lines[0].ranges, &[(4, 7), (8, 11)]);
        assert_eq!(
            (&*lines[1].text, &*lines[1].ranges),
            ("three Foo", &[(6, 9)][..])
        );
        assert_eq!(t.names(&request("ışık")), ["legacy.txt", "utf16.txt"]);
        assert_eq!(t.names(&request("istanbul")), ["legacy.txt"]);
        let whole = t.run(&Request {
            whole_word: true,
            ..request("foo")
        });
        assert_eq!(&*whole.files[0].lines[0].ranges, &[(4, 7)]);
        let case = t.run(&Request {
            case: true,
            ..request("Foo")
        });
        assert_eq!((case.lines, case.files[0].lines[0].number), (1, 3));
        let regex = t.run(&Request {
            regex: true,
            ..request("^t\\w+ f.*d$")
        });
        assert_eq!(regex.lines, 1);
        assert!(
            Matcher::new(&Request {
                regex: true,
                ..request("(")
            })
            .is_err()
        );
        let jpg = Request {
            extensions: vec!["jpg".into()],
            ..request("foo")
        };
        assert_eq!(t.names(&jpg), ["photo.jpg"]);
        // Empty matches must terminate and are not reported.
        assert_eq!(
            t.run(&Request {
                regex: true,
                ..request("x*")
            })
            .lines,
            0
        );
        for file in &t.run(&request("ı")).files {
            let l = &file.lines[0];
            let around = preview(&file.path, file.encoding, l, 1).unwrap();
            assert!(
                around
                    .iter()
                    .any(|(n, s)| *n == l.number && s.contains(&*l.text))
            );
        }
    }

    #[test]
    fn ignore_files_and_exclusions() {
        let t = Tree::new(
            "ignore",
            &[
                (".gitignore", b"*.log\n/out/\n!keep.log\n"),
                ("a.log", b"foo"),
                ("keep.log", b"foo"),
                ("src/a.rs", b"foo"),
                ("src/.gitignore", b"gen.rs\n!b.log\n"),
                ("src/gen.rs", b"foo"),
                ("src/b.log", b"foo"),
                ("out/x.rs", b"foo"),
                ("src/out/x.rs", b"foo"),
                ("node_modules/m.js", b"foo"),
                (".git/config", b"foo"),
            ],
        );
        let r = Request {
            exclusions: Exclusions::new(["node_modules"]),
            ..request("foo")
        };
        assert_eq!(
            t.names(&r),
            ["keep.log", "src/a.rs", "src/b.log", "src/out/x.rs"]
        );
        assert_eq!(
            t.names(&Request {
                gitignore: false,
                ..request("foo")
            })
            .len(),
            9
        );
    }

    #[test]
    fn matches_across_block_borders_and_huge_lines() {
        let mut big = Vec::new();
        while big.len() < 3 * BLOCK {
            big.extend(format!("line {} filler filler\n", big.len()).bytes());
            if big.len() / BLOCK != (big.len() + 40) / BLOCK {
                big.extend(b"NEEDLE at a border\n");
            }
        }
        big.extend(b"last\nlines\n");
        let mut long = vec![b'x'; 3 * MAX_LINE];
        long[2 * MAX_LINE..2 * MAX_LINE + 6].copy_from_slice(b"needle");
        let t = Tree::new("blocks", &[("big.txt", &big), ("long.txt", &long)]);
        let f = t.run(&request("needle"));
        let expected: Vec<u64> = String::from_utf8(big)
            .unwrap()
            .lines()
            .enumerate()
            .filter(|(_, l)| l.starts_with("NEEDLE"))
            .map(|(i, _)| i as u64 + 1)
            .collect();
        assert!(expected.len() >= 2);
        let numbers: Vec<u64> = f.files[0].lines.iter().map(|l| l.number).collect();
        assert_eq!(numbers, expected);
        for l in &f.files[0].lines {
            let p = preview(&f.files[0].path, Encoding::Utf8, l, 2).unwrap();
            assert_eq!(p.len(), 5);
            assert_eq!(p[2], (l.number, "NEEDLE at a border".into()));
        }
        assert_eq!(f.files[1].lines.len(), 1);
        assert!(f.files[1].lines[0].text.len() < 300);
    }

    #[test]
    fn limits_and_disappearing_files() {
        let many = "foo\n".repeat(5000);
        let t = Tree::new(
            "limits",
            &[("a.txt", many.as_bytes()), ("gone.txt", b"foo")],
        );
        fs::remove_file(t.dir.join("gone.txt")).unwrap();
        let f = t.run(&request("foo"));
        assert_eq!(
            (f.lines, f.failed, f.truncated),
            (MAX_LINES_PER_FILE, 1, true)
        );
    }
}
