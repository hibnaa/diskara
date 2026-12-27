//! Disk usage totals computed from an [`Index`], without touching the disk.
use crate::{
    index::{Children, Id, Index},
    query::Query,
    time,
};
use diskara_platform::flags;
use std::{
    collections::{HashMap, HashSet},
    io::{self, Write},
};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Totals {
    pub size: u64,
    pub allocated: u64,
    pub files: u32,
    pub folders: u32,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Extension {
    /// Folded, without dot. Empty for names without extension.
    pub name: Box<str>,
    pub totals: Totals,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Order {
    #[default]
    Allocated,
    Size,
    Files,
    Name,
    Modified,
}
/// Entries kept in the list of largest files.
const LARGEST: usize = 1000;

pub struct Usage {
    pub scope: Id,
    children: Children,
    /// By dense directory number.
    totals: Vec<Totals>,
    /// Additional names of files that were already counted. They occupy no
    /// space of their own.
    repeats: HashSet<Id>,
    /// One bit per entry for files that pass the filter, if there is one.
    counted: Option<Box<[u64]>>,
    pub extensions: Vec<Extension>,
    pub largest: Vec<Id>,
    pub denied: u32,
    pub excluded: u32,
}
impl Usage {
    /// `filter` restricts which files are counted.
    pub fn new(x: &Index, scope: Id, filter: Option<&Query>) -> Self {
        let children = Children::new(x);
        let mut totals = vec![Totals::default(); children.dirs().len()];
        // Parents before children.
        let mut order = Vec::new();
        if let Some(top) = children.dense(scope) {
            order.push((top, usize::MAX));
        }
        let mut files: Vec<(u64, Id)> = Vec::new();
        let (mut denied, mut excluded) = (0, 0);
        let mut at = 0;
        while let Some(&(dir, _)) = order.get(at) {
            let f = x.flags(children.dirs()[dir]);
            denied += u32::from(f & flags::DENIED != 0);
            excluded += u32::from(f & flags::EXCLUDED != 0);
            for &c in children.at(dir) {
                if x.is_dir(c) {
                    if let Some(d) = children.dense(c) {
                        order.push((d, at));
                    }
                } else if filter.is_none_or(|q| q.matches(x, c)) {
                    files.push((x.file_id(c), c));
                }
            }
            at += 1;
        }
        files.sort_unstable();
        let counted = filter.map(|_| {
            let mut bits = vec![0u64; x.slots().div_ceil(64)];
            for &(_, id) in &files {
                bits[id as usize / 64] |= 1 << (id % 64);
            }
            bits.into_boxed_slice()
        });
        let repeats: HashSet<Id> = files
            .windows(2)
            .filter(|w| w[0].0 == w[1].0 && w[0].0 != 0)
            .map(|w| w[1].1)
            .collect();
        let mut extensions: HashMap<Box<str>, Totals> = HashMap::new();
        for &(_, id) in &files {
            let one = Totals {
                size: x.size(id),
                allocated: if repeats.contains(&id) {
                    0
                } else {
                    x.allocated(id)
                },
                files: 1,
                folders: 0,
            };
            if let Some(d) = children.dense(x.parent(id)) {
                totals[d].add(one);
            }
            let name = x.folded(id);
            let extension = match name.rfind('.') {
                Some(i) if i > 0 && name.len() - i <= 16 => &name[i + 1..],
                _ => "",
            };
            match extensions.get_mut(extension) {
                Some(t) => t.add(one),
                None => {
                    extensions.insert(extension.into(), one);
                }
            }
        }
        for i in (1..order.len()).rev() {
            let (dir, parent) = order[i];
            let mut sum = totals[dir];
            sum.folders += 1;
            totals[order[parent].0].add(sum);
        }
        let mut extensions: Vec<_> = extensions
            .into_iter()
            .map(|(name, totals)| Extension { name, totals })
            .collect();
        extensions.sort_unstable_by(|a, b| {
            (b.totals.allocated, &a.name).cmp(&(a.totals.allocated, &b.name))
        });
        let mut largest: Vec<Id> = files
            .iter()
            .map(|f| f.1)
            .filter(|i| !repeats.contains(i))
            .collect();
        let key = |&i: &Id| std::cmp::Reverse((x.allocated(i), x.size(i), i));
        if largest.len() > LARGEST {
            largest.select_nth_unstable_by_key(LARGEST, key);
            largest.truncate(LARGEST);
        }
        largest.shrink_to_fit();
        largest.sort_unstable_by_key(key);
        Self {
            scope,
            children,
            totals,
            repeats,
            counted,
            extensions,
            largest,
            denied,
            excluded,
        }
    }
    pub fn totals(&self, x: &Index, id: Id) -> Totals {
        if let Some(d) = self.children.dense(id) {
            return self.totals[d];
        }
        let bits = self.counted.as_deref();
        // Entries added after the analysis were not counted either.
        let word = bits.map_or(u64::MAX, |b| *b.get(id as usize / 64).unwrap_or(&0));
        if word >> (id % 64) & 1 == 0 {
            return Totals::default();
        }
        Totals {
            size: x.size(id),
            allocated: if self.repeats.contains(&id) {
                0
            } else {
                x.allocated(id)
            },
            files: 1,
            folders: 0,
        }
    }
    /// The file shares its data with another counted name.
    pub fn is_repeat(&self, id: Id) -> bool {
        self.repeats.contains(&id)
    }
    pub fn repeats(&self) -> usize {
        self.repeats.len()
    }
    pub fn children(&self, x: &Index, dir: Id, order: Order, descending: bool) -> Vec<Id> {
        let mut out: Vec<Id> = self
            .children
            .of(dir)
            .iter()
            .copied()
            .filter(|&i| x.alive(i))
            // A filter also hides folders without matching files.
            .filter(|&i| self.counted.is_none() || self.totals(x, i).files > 0)
            .collect();
        out.sort_by_cached_key(|&i| {
            let t = self.totals(x, i);
            let v = match order {
                Order::Allocated => t.allocated,
                Order::Size => t.size,
                Order::Files => t.files.into(),
                Order::Modified => x.modified(i).into(),
                Order::Name => 0,
            };
            (if descending { !v } else { v }, x.folded(i).into_owned())
        });
        if order == Order::Name && descending {
            out.reverse();
        }
        out
    }
    pub fn largest_folders(&self, x: &Index, n: usize) -> Vec<Id> {
        let mut all: Vec<(u64, Id)> = self
            .children
            .dirs()
            .iter()
            .zip(&self.totals)
            .filter(|(d, t)| **d != self.scope && t.allocated > 0 && x.alive(**d))
            .map(|(&d, t)| (t.allocated, d))
            .collect();
        // Outer folders come before equally large inner ones.
        let key = |v: &(u64, Id)| (std::cmp::Reverse(v.0), v.1);
        if all.len() > n {
            all.select_nth_unstable_by_key(n, key);
            all.truncate(n);
        }
        all.sort_unstable_by_key(key);
        all.into_iter().map(|v| v.1).collect()
    }

    /// Nested squarified layout. Cells below `minimum` on either side are
    /// left out, and at most `limit` cells are produced.
    pub fn treemap(&self, x: &Index, dir: Id, area: Area, minimum: f32, limit: usize) -> Vec<Cell> {
        let mut out: Vec<Cell> = Vec::new();
        let mut queue = std::collections::VecDeque::from([(dir, area, 0u16)]);
        while let Some((dir, area, depth)) = queue.pop_front() {
            let mut items: Vec<(u64, Id)> = self
                .children
                .of(dir)
                .iter()
                .filter(|&&c| x.alive(c))
                .map(|&c| (self.totals(x, c).allocated, c))
                .filter(|v| v.0 > 0)
                .collect();
            items.sort_unstable_by_key(|v| std::cmp::Reverse(*v));
            let sizes: Vec<u64> = items.iter().map(|v| v.0).collect();
            for (area, (_, id)) in squarify(&sizes, area).into_iter().zip(items) {
                if area.w < minimum || area.h < minimum {
                    continue;
                }
                if out.len() >= limit {
                    return out;
                }
                let folder = x.is_dir(id);
                out.push(Cell {
                    id,
                    area,
                    depth,
                    folder,
                });
                // Leave room for a caption above nested cells.
                let caption = if area.h > 44. && area.w > 60. {
                    18.
                } else {
                    1.
                };
                let inner = Area {
                    x: area.x + 2.,
                    y: area.y + caption,
                    w: area.w - 4.,
                    h: area.h - caption - 2.,
                };
                if folder && inner.w > 2. * minimum && inner.h > 2. * minimum && depth < 12 {
                    queue.push_back((id, inner, depth + 1));
                }
            }
        }
        out
    }

    /// Write every folder, and optionally every file, below the scope.
    pub fn export(
        &self,
        x: &Index,
        format: Format,
        files: bool,
        out: &mut dyn Write,
    ) -> io::Result<u64> {
        let mut count = 0;
        match format {
            Format::Csv => writeln!(
                out,
                "\u{feff}path,type,size,allocated,files,folders,modified"
            )?,
            Format::Json => write!(out, "[")?,
        }
        let mut stack = vec![self.scope];
        while let Some(id) = stack.pop() {
            let dir = x.is_dir(id);
            if dir {
                stack.extend(
                    self.children(x, id, Order::Allocated, false)
                        .into_iter()
                        .filter(|&c| files || x.is_dir(c)),
                );
            }
            let Some(path) = x.path(id) else { continue };
            let path = path.to_string_lossy();
            let t = self.totals(x, id);
            let kind = if dir { "folder" } else { "file" };
            let modified = match x.modified(id) {
                0 => String::new(),
                m => time::format(m),
            };
            let Totals {
                size,
                allocated,
                files,
                folders,
            } = t;
            match format {
                Format::Csv => writeln!(
                    out,
                    "\"{}\",{kind},{size},{allocated},{files},{folders},{modified}",
                    path.replace('"', "\"\"")
                )?,
                Format::Json => {
                    if count > 0 {
                        write!(out, ",")?;
                    }
                    write!(out, "\n{{\"path\":")?;
                    json_string(&path, out)?;
                    write!(
                        out,
                        ",\"type\":\"{kind}\",\"size\":{size},\"allocated\":{allocated},\"files\":{files},\"folders\":{folders},\"modified\":\"{modified}\"}}"
                    )?;
                }
            }
            count += 1;
        }
        if format == Format::Json {
            writeln!(out, "\n]")?;
        }
        out.flush()?;
        Ok(count)
    }
}
impl Totals {
    fn add(&mut self, o: Self) {
        self.size += o.size;
        self.allocated += o.allocated;
        self.files += o.files;
        self.folders += o.folders;
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    Csv,
    Json,
}
fn json_string(s: &str, out: &mut dyn Write) -> io::Result<()> {
    write!(out, "\"")?;
    for c in s.chars() {
        match c {
            '"' | '\\' => write!(out, "\\{c}")?,
            c if (c as u32) < 32 => write!(out, "\\u{:04x}", c as u32)?,
            c => write!(out, "{c}")?,
        }
    }
    write!(out, "\"")
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Area {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Cell {
    pub id: Id,
    pub area: Area,
    pub depth: u16,
    pub folder: bool,
}
/// Squarified treemap (Bruls, Huizing, van Wijk). `sizes` is descending.
pub fn squarify(sizes: &[u64], mut area: Area) -> Vec<Area> {
    let mut out = Vec::with_capacity(sizes.len());
    let mut left: f64 = sizes.iter().map(|&s| s as f64).sum();
    let mut at = 0;
    while at < sizes.len() {
        let space = f64::from(area.w.max(0.)) * f64::from(area.h.max(0.));
        if left <= 0. || space <= 0. {
            out.resize(
                sizes.len(),
                Area {
                    w: 0.,
                    h: 0.,
                    ..area
                },
            );
            break;
        }
        let scale = space / left;
        let side = f64::from(area.w.min(area.h));
        let first = sizes[at] as f64 * scale;
        let (mut sum, mut n) = (first, 1);
        let ratio = |sum: f64, small: f64| {
            let thickness = sum / side;
            let worst = |v: f64| (thickness * thickness / v).max(v / (thickness * thickness));
            worst(first).max(worst(small))
        };
        let mut best = ratio(sum, first);
        while let Some(&next) = sizes.get(at + n) {
            let v = (next as f64 * scale).max(f64::MIN_POSITIVE);
            let r = ratio(sum + v, v);
            if r > best {
                break;
            }
            best = r;
            sum += v;
            n += 1;
        }
        let thickness = (sum / side) as f32;
        let mut offset = 0.;
        let wide = area.w >= area.h;
        for &s in &sizes[at..at + n] {
            let length = (s as f64 * scale / f64::from(thickness)) as f32;
            out.push(if wide {
                Area {
                    x: area.x,
                    y: area.y + offset,
                    w: thickness,
                    h: length,
                }
            } else {
                Area {
                    x: area.x + offset,
                    y: area.y,
                    w: length,
                    h: thickness,
                }
            });
            offset += length;
        }
        if wide {
            area.x += thickness;
            area.w -= thickness;
        } else {
            area.y += thickness;
            area.h -= thickness;
        }
        left -= sizes[at..at + n].iter().map(|&s| s as f64).sum::<f64>();
        at += n;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        index::{ROOT, tests::entry},
        query::Options,
    };
    use std::path::Path;

    fn sample() -> Index {
        let mut x = Index::new(Path::new(if cfg!(windows) { r"C:\" } else { "/" }), 1);
        let a = x.push(ROOT, &entry("a", 1, 0, true)).unwrap();
        let b = x.push(a, &entry("b,\"q\"", 2, 0, true)).unwrap();
        x.push(b, &entry("big.iso", 3, 1000, false)).unwrap();
        x.push(a, &entry("link.iso", 3, 1000, false)).unwrap();
        x.push(ROOT, &entry("x.txt", 4, 50, false)).unwrap();
        x.push(ROOT, &entry("README", 5, 5, false)).unwrap();
        x.push(ROOT, &entry("empty", 6, 0, true)).unwrap();
        x
    }
    #[test]
    fn totals_count_hard_links_once() {
        let mut x = sample();
        let u = Usage::new(&x, ROOT, None);
        let t = u.totals(&x, ROOT);
        assert_eq!(
            (t.size, t.allocated, t.files, t.folders),
            (2055, 1055, 4, 3)
        );
        assert_eq!((u.repeats(), u.totals(&x, 1).allocated), (1, 1000));
        assert_eq!(u.extensions[0].name.as_ref(), "iso");
        assert_eq!((u.extensions[0].totals.files, u.extensions.len()), (2, 3));
        assert_eq!(u.largest.len(), 3);
        assert_eq!(u.children(&x, ROOT, Order::Allocated, true), [1, 5, 6, 7]);
        assert_eq!(u.children(&x, ROOT, Order::Name, true), [5, 6, 7, 1]);
        assert_eq!(u.largest_folders(&x, 1), [1]);
        let q = Query::parse("ext:txt", Options::default()).unwrap();
        assert_eq!(Usage::new(&x, ROOT, Some(&q)).totals(&x, ROOT).size, 50);
        assert_eq!(Usage::new(&x, 2, None).totals(&x, 2).allocated, 1000);
        // A later move behind its children in entry order stays correct.
        let late = x.push(ROOT, &entry("late", 9, 0, true)).unwrap();
        x.relocate(1, late, "a");
        let u = Usage::new(&x, ROOT, None);
        assert_eq!(u.totals(&x, late).allocated, 1000);
    }
    #[test]
    fn filters_apply_to_every_view() {
        let x = sample();
        let q = Query::parse("ext:txt", Options::default()).unwrap();
        let u = Usage::new(&x, ROOT, Some(&q));
        assert_eq!(u.children(&x, ROOT, Order::Name, false), [5]);
        assert_eq!(u.totals(&x, 6), Totals::default());
        let area = Area {
            w: 100.,
            h: 100.,
            ..Default::default()
        };
        let cells = u.treemap(&x, ROOT, area, 1., 100);
        assert_eq!(cells.iter().map(|c| c.id).collect::<Vec<_>>(), [5]);
        let mut csv = Vec::new();
        assert_eq!(u.export(&x, Format::Csv, true, &mut csv).unwrap(), 2);
    }
    #[test]
    fn exports_are_well_formed() {
        let x = sample();
        let u = Usage::new(&x, ROOT, None);
        let mut csv = Vec::new();
        assert_eq!(u.export(&x, Format::Csv, true, &mut csv).unwrap(), 8);
        let csv = String::from_utf8(csv).unwrap();
        assert_eq!(csv.lines().count(), 9);
        assert!(csv.contains("b,\"\"q\"\"\",folder,1000,1000,1,0,"));
        let mut json = Vec::new();
        assert_eq!(u.export(&x, Format::Json, false, &mut json).unwrap(), 4);
        let json = String::from_utf8(json).unwrap();
        assert!(json.starts_with("[\n{\"path\":") && json.ends_with("}\n]\n"));
        assert!(json.contains("b,\\\"q\\\""));
    }
    #[test]
    fn treemap_areas_are_proportional_and_disjoint() {
        let sizes = [600, 600, 400, 300, 200, 200, 100, 1, 0];
        let area = Area {
            x: 10.,
            y: 5.,
            w: 600.,
            h: 400.,
        };
        let cells = squarify(&sizes, area);
        assert_eq!(cells.len(), sizes.len());
        let total: u64 = sizes.iter().sum();
        for (c, s) in cells.iter().zip(sizes) {
            let expected = 240_000. * s as f32 / total as f32;
            assert!((c.w * c.h - expected).abs() < 2., "{c:?}");
            assert!(c.x >= 9.9 && c.y >= 4.9 && c.x + c.w < 610.1 && c.y + c.h < 405.1);
        }
        for (i, a) in cells.iter().enumerate() {
            for b in &cells[i + 1..] {
                let w = (a.x + a.w).min(b.x + b.w) - a.x.max(b.x);
                let h = (a.y + a.h).min(b.y + b.h) - a.y.max(b.y);
                assert!(w < 0.01 || h < 0.01, "{a:?} {b:?}");
            }
        }
        let x = sample();
        let cells = Usage::new(&x, ROOT, None).treemap(&x, ROOT, area, 3., 100);
        assert_eq!(cells[0].id, 1);
        assert!(cells.iter().any(|c| c.id == 3 && c.depth == 2));
        assert!(squarify(&[5], Area::default()).len() == 1);
    }
}
