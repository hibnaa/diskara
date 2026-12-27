//! Compact column store for the names and metadata of one volume.
//!
//! Folded names are stored back to back in one buffer, so a substring search
//! is a single vectorized scan. A bitmap remembers which ASCII letters were
//! upper case. Names that cannot be rebuilt from that are kept separately.
//! Entry numbers stay valid for the lifetime of an index: removal only marks
//! an entry, and [`Index::compacted`] produces a new one.
use crate::fold::fold_into;
use diskara_platform::{Entry, flags};
use std::{
    borrow::Cow,
    collections::HashMap,
    path::{MAIN_SEPARATOR, Path, PathBuf},
};

pub type Id = u32;
pub const ROOT: Id = 0;
/// Internal marker in the stored flags.
pub(crate) const DEAD: u16 = 1 << 15;
/// Never part of valid UTF-8, so it cannot match a query.
const BLANK: u8 = 0xff;
/// Values that do not fit in 32 bits are looked up in a side table.
const LARGE: u32 = u32::MAX;
const MAX_DEPTH: usize = 4096;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Full {
    /// The configured memory budget is used up.
    Memory,
    /// Entry numbers or name offsets would exceed 32 bits.
    Capacity,
}

pub struct Index {
    pub(crate) root: String,
    /// Bytes per unit in `allocated`.
    pub(crate) unit: u32,
    pub(crate) offsets: Vec<u32>,
    pub(crate) names: Vec<u8>,
    pub(crate) upper: Vec<u8>,
    pub(crate) parents: Vec<Id>,
    pub(crate) sizes: Vec<u32>,
    pub(crate) allocated: Vec<u32>,
    pub(crate) modified: Vec<u32>,
    pub(crate) created: Vec<u32>,
    pub(crate) flags: Vec<u16>,
    pub(crate) files: Vec<u64>,
    pub(crate) large: HashMap<Id, u64>,
    pub(crate) large_allocated: HashMap<Id, u64>,
    /// Exact spelling where the bitmap is not enough.
    pub(crate) exact: HashMap<Id, Box<str>>,
    /// Current names of directories renamed in place.
    pub(crate) renamed: HashMap<Id, Box<str>>,
    /// Directory entries ordered by file identity, plus later additions.
    sorted_dirs: Vec<Id>,
    new_dirs: HashMap<u64, Id>,
    pub(crate) dead: usize,
    scratch: String,
}

/// Amortized growth by a quarter keeps slack low for large columns.
fn push<T>(v: &mut Vec<T>, value: T) {
    if v.len() == v.capacity() {
        v.reserve_exact(v.len() / 4 + 1024);
    }
    v.push(value);
}

impl Index {
    pub fn new(root: &Path, unit: u32) -> Self {
        let mut root = root.to_string_lossy().into_owned();
        if !root.ends_with(MAIN_SEPARATOR) {
            root.push(MAIN_SEPARATOR);
        }
        let mut index = Self::empty(root, unit.max(1));
        let top = Entry {
            flags: flags::DIR,
            ..Default::default()
        };
        index.push(ROOT, &top).expect("first entry");
        index
    }
    pub(crate) fn empty(root: String, unit: u32) -> Self {
        Self {
            root,
            unit,
            offsets: vec![0],
            names: Vec::new(),
            upper: Vec::new(),
            parents: Vec::new(),
            sizes: Vec::new(),
            allocated: Vec::new(),
            modified: Vec::new(),
            created: Vec::new(),
            flags: Vec::new(),
            files: Vec::new(),
            large: HashMap::new(),
            large_allocated: HashMap::new(),
            exact: HashMap::new(),
            renamed: HashMap::new(),
            sorted_dirs: Vec::new(),
            new_dirs: HashMap::new(),
            dead: 0,
            scratch: String::new(),
        }
    }
    pub fn root(&self) -> &Path {
        Path::new(&self.root)
    }
    /// Entry slots including removed ones. Valid identifiers are below this.
    pub fn slots(&self) -> usize {
        self.parents.len()
    }
    /// Live entries, without the root itself.
    pub fn len(&self) -> usize {
        self.slots() - self.dead - 1
    }
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
    pub fn removed(&self) -> usize {
        self.dead
    }
    /// Heap memory owned by the columns.
    pub fn memory(&self) -> u64 {
        let words = self.offsets.capacity()
            + self.parents.capacity()
            + self.sizes.capacity()
            + self.allocated.capacity()
            + self.modified.capacity()
            + self.created.capacity()
            + self.sorted_dirs.capacity();
        let maps = (self.large.capacity() + self.large_allocated.capacity()) * 17
            + self.new_dirs.capacity() * 17
            + (self.exact.capacity() + self.renamed.capacity()) * 25
            + self.exact.values().map(|s| s.len() + 16).sum::<usize>();
        (words * 4
            + self.flags.capacity() * 2
            + self.files.capacity() * 8
            + self.names.capacity()
            + self.upper.capacity()
            + maps) as u64
    }

    /// Append an entry. Its parent may be added later in bulk loads.
    pub fn push(&mut self, parent: Id, e: &Entry) -> Result<Id, Full> {
        let id = self.slots();
        let start = self.names.len();
        if id >= LARGE as usize || start + e.name.len() * 3 >= LARGE as usize {
            return Err(Full::Capacity);
        }
        let id = id as Id;
        self.write_name(id, &e.name);
        push(&mut self.offsets, self.names.len() as u32);
        push(&mut self.parents, parent);
        push(&mut self.sizes, 0);
        push(&mut self.allocated, 0);
        push(&mut self.modified, 0);
        push(&mut self.created, 0);
        push(&mut self.flags, 0);
        push(&mut self.files, e.id);
        self.set_metadata(id, e);
        // A link has the identity of the link or of another file system.
        if e.id != 0 && e.flags & (flags::DIR | flags::LINK) == flags::DIR {
            self.new_dirs.insert(e.id, id);
        }
        Ok(id)
    }
    fn write_name(&mut self, id: Id, name: &str) {
        let start = self.names.len();
        let mut folded = std::mem::take(&mut self.scratch);
        folded.clear();
        fold_into(name, &mut folded);
        let need = folded.len();
        if self.names.capacity() - start < need {
            self.names.reserve_exact(start / 4 + need + 16 * 1024);
        }
        self.names.extend_from_slice(folded.as_bytes());
        self.scratch = folded;
        self.upper.resize(self.names.len().div_ceil(8), 0);
        if self.names.len() - start == name.len() {
            for (i, b) in name.bytes().enumerate() {
                if b.is_ascii_uppercase() {
                    let at = start + i;
                    self.upper[at / 8] |= 1 << (at % 8);
                }
            }
        }
        if !self.spells(start, name) {
            self.exact.insert(id, name.into());
        }
    }
    fn spells(&self, start: usize, name: &str) -> bool {
        self.names.len() - start == name.len()
            && name
                .bytes()
                .enumerate()
                .all(|(i, b)| self.byte(start + i) == b)
    }
    fn byte(&self, at: usize) -> u8 {
        let b = self.names[at];
        if self.upper[at / 8] >> (at % 8) & 1 == 1 {
            b.to_ascii_uppercase()
        } else {
            b
        }
    }
    /// Update everything except name, parent and kind. Returns false when
    /// nothing changed.
    pub fn set_metadata(&mut self, id: Id, e: &Entry) -> bool {
        let i = id as usize;
        let small = |v: u64| u32::try_from(v).unwrap_or(LARGE);
        let units = e.allocated.div_ceil(self.unit.into());
        let next = (small(e.size), small(units), e.modified, e.created, e.flags);
        let old = (
            self.sizes[i],
            self.allocated[i],
            self.modified[i],
            self.created[i],
            self.flags[i],
        );
        if next == old && next.0 != LARGE && next.1 != LARGE {
            return false;
        }
        (
            self.sizes[i],
            self.allocated[i],
            self.modified[i],
            self.created[i],
            self.flags[i],
        ) = next;
        let mut changed = next != old;
        for (map, value, stored) in [
            (&mut self.large, e.size, next.0),
            (&mut self.large_allocated, units, next.1),
        ] {
            changed |= if stored == LARGE {
                map.insert(id, value) != Some(value)
            } else {
                map.remove(&id).is_some()
            };
        }
        changed
    }
    pub(crate) fn finish_loading(&mut self) {
        self.new_dirs = HashMap::new();
        let mut dirs: Vec<Id> = (0..self.slots() as Id)
            .filter(|&i| self.flags[i as usize] & (flags::DIR | flags::LINK | DEAD) == flags::DIR)
            .collect();
        dirs.sort_unstable_by_key(|&i| self.files[i as usize]);
        self.sorted_dirs = dirs;
    }
    /// Release growth slack and index directories compactly after a scan.
    pub fn seal(&mut self) {
        self.finish_loading();
        self.offsets.shrink_to_fit();
        self.names.shrink_to_fit();
        self.upper.shrink_to_fit();
        self.parents.shrink_to_fit();
        self.sizes.shrink_to_fit();
        self.allocated.shrink_to_fit();
        self.modified.shrink_to_fit();
        self.created.shrink_to_fit();
        self.flags.shrink_to_fit();
        self.files.shrink_to_fit();
        self.sorted_dirs.shrink_to_fit();
        self.exact.shrink_to_fit();
    }

    pub fn alive(&self, id: Id) -> bool {
        self.flags.get(id as usize).is_some_and(|f| f & DEAD == 0)
    }
    pub fn flags(&self, id: Id) -> u16 {
        self.flags[id as usize] & !DEAD
    }
    pub fn is_dir(&self, id: Id) -> bool {
        self.flags[id as usize] & flags::DIR != 0
    }
    pub fn parent(&self, id: Id) -> Id {
        self.parents[id as usize]
    }
    pub fn size(&self, id: Id) -> u64 {
        match self.sizes[id as usize] {
            LARGE => self.large.get(&id).copied().unwrap_or(LARGE.into()),
            v => v.into(),
        }
    }
    pub fn allocated(&self, id: Id) -> u64 {
        let units = match self.allocated[id as usize] {
            LARGE => self
                .large_allocated
                .get(&id)
                .copied()
                .unwrap_or(LARGE.into()),
            v => v.into(),
        };
        units.saturating_mul(self.unit.into())
    }
    pub fn modified(&self, id: Id) -> u32 {
        self.modified[id as usize]
    }
    pub fn created(&self, id: Id) -> u32 {
        self.created[id as usize]
    }
    pub fn file_id(&self, id: Id) -> u64 {
        self.files[id as usize]
    }
    pub(crate) fn span(&self, id: Id) -> std::ops::Range<usize> {
        self.offsets[id as usize] as usize..self.offsets[id as usize + 1] as usize
    }
    /// Folded name. The stored bytes are valid UTF-8 unless renamed.
    pub fn folded(&self, id: Id) -> Cow<'_, str> {
        if !self.renamed.is_empty()
            && let Some(name) = self.renamed.get(&id)
        {
            return crate::fold::fold(name).into();
        }
        String::from_utf8_lossy(&self.names[self.span(id)])
    }
    pub(crate) fn folded_bytes(&self, id: Id) -> Cow<'_, [u8]> {
        if !self.renamed.is_empty()
            && let Some(name) = self.renamed.get(&id)
        {
            return crate::fold::fold(name).into_bytes().into();
        }
        self.names[self.span(id)].into()
    }
    pub fn write_name_to(&self, id: Id, out: &mut String) {
        if let Some(name) = self.renamed.get(&id).or_else(|| self.exact.get(&id)) {
            out.push_str(name);
            return;
        }
        let span = self.span(id);
        if self.names[span.clone()].is_ascii() {
            out.extend(span.map(|i| self.byte(i) as char));
        } else {
            let bytes: Vec<u8> = span.map(|i| self.byte(i)).collect();
            out.push_str(&String::from_utf8_lossy(&bytes));
        }
    }
    pub fn name(&self, id: Id) -> String {
        let mut s = String::new();
        self.write_name_to(id, &mut s);
        s
    }
    /// Ancestors from `id` up to, but excluding, the root. `None` when any of
    /// them was removed.
    pub(crate) fn chain(&self, id: Id, out: &mut Vec<Id>) -> Option<()> {
        out.clear();
        let mut at = id;
        while at != ROOT {
            if !self.alive(at) || out.len() > MAX_DEPTH {
                return None;
            }
            out.push(at);
            at = self.parent(at);
        }
        Some(())
    }
    pub fn path(&self, id: Id) -> Option<PathBuf> {
        let mut chain = Vec::with_capacity(16);
        self.chain(id, &mut chain)?;
        if chain.is_empty() {
            // Only volume roots keep their final separator.
            let short = Path::new(self.root.trim_end_matches(MAIN_SEPARATOR));
            let folder = short.parent().is_some();
            return Some(if folder { short } else { self.root() }.into());
        }
        let mut s = String::with_capacity(self.root.len() + chain.len() * 16);
        s.push_str(&self.root);
        for (i, &part) in chain.iter().rev().enumerate() {
            if i > 0 {
                s.push(MAIN_SEPARATOR);
            }
            self.write_name_to(part, &mut s);
        }
        Some(s.into())
    }
    pub fn directory_by_file(&self, file: u64) -> Option<Id> {
        if let Some(&id) = self.new_dirs.get(&file) {
            return self.alive(id).then_some(id);
        }
        let at = self
            .sorted_dirs
            .binary_search_by_key(&file, |&i| self.files[i as usize])
            .ok()?;
        Some(self.sorted_dirs[at]).filter(|&id| self.alive(id) && self.is_dir(id))
    }
    /// Resolve absolute paths of directories with one pass per path level.
    pub fn resolve(&self, paths: &[&Path]) -> Vec<Option<Id>> {
        let mut parts: Vec<Option<(Id, Vec<String>)>> = paths
            .iter()
            .map(|p| {
                let text = p.to_string_lossy();
                let rest = strip_root(&text, &self.root)?;
                let mut names: Vec<String> = rest
                    .split(['/', MAIN_SEPARATOR])
                    .filter(|s| !s.is_empty())
                    .map(comparable)
                    .collect();
                names.reverse();
                Some((ROOT, names))
            })
            .collect();
        let mut name = String::new();
        loop {
            // Remaining work by current parent and next component.
            let mut wanted: HashMap<Id, Vec<usize>> = HashMap::new();
            for (i, p) in parts.iter().enumerate() {
                if let Some((at, rest)) = p
                    && !rest.is_empty()
                {
                    wanted.entry(*at).or_default().push(i);
                }
            }
            if wanted.is_empty() {
                break;
            }
            let mut found: Vec<Option<Id>> = vec![None; parts.len()];
            for id in 1..self.slots() {
                if self.flags[id] & (flags::DIR | DEAD) != flags::DIR {
                    continue;
                }
                let Some(list) = wanted.get(&self.parents[id]) else {
                    continue;
                };
                name.clear();
                self.write_name_to(id as Id, &mut name);
                let key = comparable(&name);
                for &i in list {
                    if parts[i].as_ref().unwrap().1.last() == Some(&key) {
                        found[i] = Some(id as Id);
                    }
                }
            }
            for i in wanted.into_values().flatten() {
                match (found[i], &mut parts[i]) {
                    (Some(id), Some((at, rest))) => {
                        *at = id;
                        rest.pop();
                    }
                    (_, p) => *p = None,
                }
            }
        }
        parts.into_iter().map(|p| p.map(|(id, _)| id)).collect()
    }

    pub fn remove(&mut self, id: Id) {
        if id == ROOT || !self.alive(id) {
            return;
        }
        self.flags[id as usize] |= DEAD;
        self.blank(id);
        self.exact.remove(&id);
        self.renamed.remove(&id);
        self.large.remove(&id);
        self.large_allocated.remove(&id);
        self.dead += 1;
    }
    fn blank(&mut self, id: Id) {
        let span = self.span(id);
        self.names[span].fill(BLANK);
    }
    /// Mark everything below removed directories. One pass over all parents.
    pub fn remove_orphans(&mut self) {
        // 0 unknown, 1 reachable, 2 orphaned.
        let mut state = vec![0u8; self.slots()];
        state[0] = 1;
        let mut trail = Vec::new();
        for id in 1..self.slots() {
            trail.clear();
            let mut at = id;
            while state[at] == 0 && trail.len() <= MAX_DEPTH {
                if self.flags[at] & DEAD != 0 {
                    state[at] = 2;
                    break;
                }
                trail.push(at);
                at = self.parents[at] as usize;
            }
            let result = if state[at] == 1 { 1 } else { 2 };
            for &t in &trail {
                state[t] = result;
            }
        }
        for (id, s) in state.into_iter().enumerate() {
            if s == 2 {
                self.remove(id as Id);
            }
        }
    }
    /// Move or rename in place, keeping the identity of a whole subtree.
    pub fn relocate(&mut self, id: Id, parent: Id, name: &str) {
        debug_assert!(id != ROOT);
        self.parents[id as usize] = parent;
        if self.name(id) != name {
            self.blank(id);
            self.exact.remove(&id);
            self.renamed.insert(id, name.into());
        }
    }
    /// Whether `ancestor` contains `id` or is the same entry.
    pub fn within(&self, id: Id, ancestor: Id) -> bool {
        let mut at = id;
        for _ in 0..MAX_DEPTH {
            if at == ancestor {
                return true;
            }
            if at == ROOT {
                return false;
            }
            at = self.parent(at);
        }
        false
    }
    pub(crate) fn set_parent(&mut self, id: Id, parent: Id) {
        self.parents[id as usize] = parent;
    }
    pub(crate) fn mark(&mut self, id: Id, flag: u16) {
        self.flags[id as usize] |= flag;
    }

    /// Copy without removed entries. Entry numbers change.
    pub fn compacted(&self) -> Self {
        let mut map = vec![u32::MAX; self.slots()];
        let mut next = 0;
        for id in 0..self.slots() {
            if self.flags[id] & DEAD == 0 {
                map[id] = next;
                next += 1;
            }
        }
        let mut out = Self::empty(self.root.clone(), self.unit);
        let n = next as usize;
        out.offsets.reserve_exact(n);
        for v in [
            &mut out.parents,
            &mut out.sizes,
            &mut out.allocated,
            &mut out.modified,
            &mut out.created,
        ] {
            v.reserve_exact(n);
        }
        out.flags.reserve_exact(n);
        out.files.reserve_exact(n);
        let mut name = String::new();
        for id in (0..self.slots() as Id).filter(|&id| self.alive(id)) {
            name.clear();
            self.write_name_to(id, &mut name);
            let fresh = out.slots() as Id;
            out.write_name(fresh, &name);
            let i = id as usize;
            out.offsets.push(out.names.len() as u32);
            // A live entry below a removed one is attached to the root until
            // the next refresh. `remove_orphans` prevents this in practice.
            let parent = map[self.parents[i] as usize];
            out.parents
                .push(if parent == u32::MAX { ROOT } else { parent });
            out.sizes.push(self.sizes[i]);
            out.allocated.push(self.allocated[i]);
            out.modified.push(self.modified[i]);
            out.created.push(self.created[i]);
            out.flags.push(self.flags[i]);
            out.files.push(self.files[i]);
            if let Some(&v) = self.large.get(&id) {
                out.large.insert(fresh, v);
            }
            if let Some(&v) = self.large_allocated.get(&id) {
                out.large_allocated.insert(fresh, v);
            }
        }
        out.seal();
        out
    }
}

/// Component comparison used by the platform's path lookup.
fn comparable(s: &str) -> String {
    if cfg!(windows) {
        s.to_lowercase()
    } else {
        s.to_owned()
    }
}
/// The part of `path` below `root`, ignoring extended-length prefixes.
pub(crate) fn strip_root<'a>(path: &'a str, root: &str) -> Option<&'a str> {
    let clean = |s: &'a str| s.strip_prefix(r"\\?\").unwrap_or(s);
    let path = if cfg!(windows) { clean(path) } else { path };
    let root = if cfg!(windows) {
        root.strip_prefix(r"\\?\").unwrap_or(root)
    } else {
        root
    };
    let short = root.trim_end_matches(MAIN_SEPARATOR);
    let head = path.get(..short.len())?;
    let same = if cfg!(windows) {
        head.to_lowercase() == short.to_lowercase()
    } else {
        head == short
    };
    let rest = &path[short.len()..];
    (same && (rest.is_empty() || rest.starts_with(['/', MAIN_SEPARATOR]))).then_some(rest)
}

/// Children of every directory in compressed form. Built on demand because
/// only tree-shaped operations need it.
pub struct Children {
    /// Directory entries in ascending order.
    dirs: Vec<Id>,
    starts: Vec<u32>,
    items: Vec<Id>,
}
impl Children {
    pub fn new(index: &Index) -> Self {
        let dirs: Vec<Id> = (0..index.slots() as Id)
            .filter(|&i| index.alive(i) && index.is_dir(i))
            .collect();
        // Map entry numbers to dense directory numbers through a bitmap with
        // running counts: 5 bits per entry instead of 32.
        let rank = Rank::new(index.slots(), &dirs);
        let mut starts = vec![0u32; dirs.len() + 1];
        let live = || (1..index.slots()).filter(|&i| index.flags[i] & DEAD == 0);
        for i in live() {
            if let Some(d) = rank.get(index.parents[i]) {
                starts[d + 1] += 1;
            }
        }
        for i in 1..starts.len() {
            starts[i] += starts[i - 1];
        }
        let mut next = starts.clone();
        let mut items = vec![0; *starts.last().unwrap() as usize];
        for i in live() {
            if let Some(d) = rank.get(index.parents[i]) {
                items[next[d] as usize] = i as Id;
                next[d] += 1;
            }
        }
        Self {
            dirs,
            starts,
            items,
        }
    }
    pub fn dirs(&self) -> &[Id] {
        &self.dirs
    }
    pub fn dense(&self, dir: Id) -> Option<usize> {
        self.dirs.binary_search(&dir).ok()
    }
    pub fn of(&self, dir: Id) -> &[Id] {
        self.dense(dir).map_or(&[], |d| self.at(d))
    }
    pub fn at(&self, dense: usize) -> &[Id] {
        &self.items[self.starts[dense] as usize..self.starts[dense + 1] as usize]
    }
}
struct Rank {
    bits: Vec<u64>,
    counts: Vec<u32>,
}
impl Rank {
    fn new(slots: usize, members: &[Id]) -> Self {
        let mut bits = vec![0u64; slots.div_ceil(64)];
        for &m in members {
            bits[m as usize / 64] |= 1 << (m % 64);
        }
        let mut total = 0;
        let counts = bits
            .iter()
            .map(|b| {
                let before = total;
                total += b.count_ones();
                before
            })
            .collect();
        Self { bits, counts }
    }
    fn get(&self, id: Id) -> Option<usize> {
        let (word, bit) = (id as usize / 64, id % 64);
        let b = self.bits[word];
        (b >> bit & 1 == 1)
            .then(|| (self.counts[word] + (b & ((1u64 << bit) - 1)).count_ones()) as usize)
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub fn entry(name: &str, id: u64, size: u64, dir: bool) -> Entry {
        Entry {
            name: name.into(),
            id,
            size,
            allocated: size,
            created: 10,
            modified: 20,
            flags: if dir { flags::DIR } else { 0 },
        }
    }
    pub fn sample() -> Index {
        let root = if cfg!(windows) { r"C:\" } else { "/" };
        let mut x = Index::new(Path::new(root), 1);
        let docs = x.push(ROOT, &entry("Docs", 2, 0, true)).unwrap();
        let sub = x.push(docs, &entry("ALT Klasör", 3, 0, true)).unwrap();
        x.push(sub, &entry("Rapor İÇ 東京.TXT", 4, 10, false))
            .unwrap();
        x.push(docs, &entry("photo.JPG", 5, 5 << 32, false))
            .unwrap();
        x.push(ROOT, &entry("docs.txt", 6, 7, false)).unwrap();
        x
    }

    #[test]
    fn root_paths_end_like_the_system_writes_them() {
        let path = |s: &str| Index::new(Path::new(s), 1).path(ROOT).unwrap();
        let cases: &[(&str, &str)] = if cfg!(windows) {
            &[(r"C:\", r"C:\"), (r"C:\a\", r"C:\a"), (r"C:\a", r"C:\a")]
        } else {
            &[("/", "/"), ("/a/", "/a"), ("/a", "/a")]
        };
        for (input, expected) in cases {
            assert_eq!(path(input).as_os_str(), *expected);
        }
    }
    #[test]
    fn names_paths_and_large_values() {
        let mut x = sample();
        for sealed in [false, true] {
            if sealed {
                x.seal();
            }
            assert_eq!(x.name(3), "Rapor İÇ 東京.TXT");
            assert_eq!(x.folded(3), "rapor iç 東京.txt");
            assert_eq!(x.name(4), "photo.JPG");
            assert_eq!(x.size(4), 5 << 32);
            assert_eq!(x.allocated(4), 5 << 32);
            assert!(!x.exact.contains_key(&4) && x.exact.contains_key(&3));
            assert_eq!(x.directory_by_file(3), Some(2));
            assert_eq!(x.directory_by_file(4), None);
            let p = x.path(3).unwrap();
            let expected = x
                .root()
                .join("Docs")
                .join("ALT Klasör")
                .join("Rapor İÇ 東京.TXT");
            assert_eq!(p, expected);
        }
        let parent = x.path(2).unwrap();
        let found = x.resolve(&[&parent, x.root(), Path::new("Q:/nope"), &parent.join("x")]);
        assert_eq!(found, [Some(2), Some(0), None, None]);
    }

    #[test]
    fn relocation_removal_and_compaction() {
        let mut x = sample();
        x.relocate(2, ROOT, "Yeni AD");
        assert_eq!(
            (x.name(2), x.folded(2)),
            ("Yeni AD".into(), "yeni ad".into())
        );
        assert_eq!(x.path(3).unwrap(), x.root().join("Yeni AD").join(x.name(3)));
        x.remove(1);
        assert_eq!(x.path(4), None);
        x.remove_orphans();
        assert!(!x.alive(4) && x.alive(3));
        assert_eq!((x.len(), x.removed()), (3, 2));
        let y = x.compacted();
        assert_eq!((y.len(), y.removed(), y.slots()), (3, 0, 4));
        assert_eq!(y.path(2).unwrap(), x.path(3).unwrap());
        assert!(y.renamed.is_empty());
        assert_eq!(y.directory_by_file(3), Some(1));
        let c = Children::new(&y);
        assert_eq!(
            (c.of(ROOT), c.of(1), c.of(2)),
            (&[1, 3][..], &[2][..], &[][..])
        );
    }

    #[test]
    fn metadata_updates_report_changes() {
        let mut x = sample();
        assert!(!x.set_metadata(4, &entry("photo.JPG", 5, 5 << 32, false)));
        assert!(x.set_metadata(4, &entry("photo.JPG", 5, 6 << 32, false)));
        assert!(x.set_metadata(4, &entry("photo.JPG", 5, 1, false)));
        assert!(!x.set_metadata(4, &entry("photo.JPG", 5, 1, false)));
        assert_eq!(
            (x.size(4), x.large.len(), x.large_allocated.len()),
            (1, 0, 0)
        );
    }
}
