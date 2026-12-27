//! Disk usage page: folder tree, map, largest entries and types.
use crate::{
    look::{
        self, Class, Line, TEXT, button, count, date, field, fixed, flexible, label, percent, size,
        width,
    },
    page::{Action, Cx, DoubleClick, Page, PickFor, below, entry_menu, place_menu, place_name},
    shared::{Task, peek},
};
use diskara_engine::{
    catalog::Store,
    index::{Id as Entry, Index},
    query::{Invalid, Options, Query},
    scan::Exclusions,
    time,
    usage::{Area, Cell, Format, Order, Usage},
};
use nativyra::*;
use std::{
    collections::HashSet,
    io::{self, BufWriter, Write},
    path::{Path, PathBuf},
    sync::Arc,
    time::Instant,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Tab {
    Tree,
    Map,
    Files,
    Folders,
    Types,
}
const TABS: [Tab; 5] = [Tab::Tree, Tab::Map, Tab::Files, Tab::Folders, Tab::Types];
const TREE: [Order; 6] = [
    Order::Name,
    Order::Allocated,
    Order::Allocated,
    Order::Size,
    Order::Files,
    Order::Modified,
];

struct Analysis {
    store: Arc<Store>,
    epoch: u64,
    usage: Usage,
    folders: Vec<Entry>,
    seconds: f64,
}
enum Outcome {
    Done(Box<Analysis>),
    Unreadable,
}
pub struct Disk {
    pub page: Id,
    place_button: Id,
    go: Id,
    pause: Id,
    export: Id,
    filter: Id,
    tabs: [Id; 5],
    info: Id,
    pub table: Table,
    up: Id,
    here: Id,
    map: Id,
    legend: Id,
    tab: Tab,
    pub place: Option<PathBuf>,
    task: Option<Task<Option<Outcome>>>,
    export_task: Option<Task<io::Result<PathBuf>>>,
    done: Option<Arc<Analysis>>,
    problem: Option<String>,
    order: Order,
    descending: bool,
    open: HashSet<Entry>,
    /// Visible tree rows with their depth and parent total.
    rows: Vec<(Entry, u16, u64)>,
    /// Folder shown in the map.
    top: Entry,
    cells: Vec<Cell>,
    hovered: Option<Entry>,
    clicks: DoubleClick,
    pub stale: bool,
}

impl Disk {
    pub fn new(cx: &mut Cx) -> Self {
        let ui = &mut *cx.ui;
        let page = ui.group(Rect::default());
        let mut b = || button(ui, page, "");
        let (place_button, go, pause, export, up) = (b(), b(), b(), b(), b());
        ui.set_style(go, Style::Accent);
        let filter = field(ui, page, "", cx.t.disk_filter);
        let tabs = TABS.map(|_| {
            let id = button(ui, page, "");
            ui.set_style(id, Style::Flat);
            id
        });
        let info = label(ui, page, "");
        ui.set_live(info, true);
        let here = label(ui, page, "");
        let legend = label(ui, page, "");
        let map = button(ui, page, "");
        ui.set_style(map, Style::Flat);
        ui.set_tab_stop(map, false);
        ui.set_kind(map, Kind::Image);
        let table = Table::new(ui, Some(page), 24.).unwrap();
        let mut s = Self {
            page,
            place_button,
            go,
            pause,
            export,
            filter,
            tabs,
            info,
            table,
            up,
            here,
            map,
            legend,
            tab: Tab::Tree,
            place: None,
            task: None,
            export_task: None,
            done: None,
            problem: None,
            order: Order::Allocated,
            descending: true,
            open: HashSet::new(),
            rows: Vec::new(),
            top: 0,
            cells: Vec::new(),
            hovered: None,
            clicks: DoubleClick::default(),
            stale: false,
        };
        s.relabel(cx);
        s
    }
    pub fn relabel(&mut self, cx: &mut Cx) {
        let t = cx.t;
        look::hint_field(cx.ui, self.filter, t.disk_filter);
        let names = [
            t.tab_tree,
            t.tab_map,
            t.tab_files,
            t.tab_folders,
            t.tab_types,
        ];
        for (id, name) in self.tabs.iter().zip(names) {
            cx.ui.set_text(*id, name);
        }
        cx.ui.set_text(self.up, t.up);
        cx.ui.set_text(self.export, &format!("{} ▾", t.export));
        self.columns(cx);
        self.controls(cx);
    }
    fn columns(&mut self, cx: &mut Cx) {
        let t = cx.t;
        let number = |name, w| look::column(name, fixed(w)).aligned(Align::End);
        let columns = match self.tab {
            Tab::Tree | Tab::Map => vec![
                look::column(t.name, flexible(180., 1.)),
                look::column(t.share, fixed(150.)),
                number(t.on_disk, 88.),
                number(t.size, 88.),
                number(t.files, 88.),
                look::column(t.modified, fixed(130.)),
            ],
            Tab::Files | Tab::Folders => vec![
                look::column(t.name, flexible(140., 2.)).fixed_order(),
                look::column(t.folder, flexible(140., 3.)).fixed_order(),
                look::column(t.share, fixed(150.)).fixed_order(),
                number(t.on_disk, 88.).fixed_order(),
                number(t.size, 88.).fixed_order(),
                look::column(t.modified, fixed(130.)).fixed_order(),
            ],
            Tab::Types => vec![
                look::column(t.file_type, flexible(140., 1.)).fixed_order(),
                look::column(t.share, fixed(200.)).fixed_order(),
                number(t.on_disk, 100.).fixed_order(),
                number(t.size, 100.).fixed_order(),
                number(t.files, 100.).fixed_order(),
            ],
        };
        self.table.set_columns(cx.ui, columns);
        self.show_order(cx);
    }
    fn show_order(&mut self, cx: &mut Cx) {
        let sort = (self.tab == Tab::Tree).then(|| {
            let column = match self.order {
                Order::Name => 0,
                Order::Allocated => 2,
                Order::Size => 3,
                Order::Files => 4,
                Order::Modified => 5,
            };
            (column, self.descending)
        });
        self.table.set_sort(cx.ui, sort);
    }
    fn controls(&mut self, cx: &mut Cx) {
        let t = cx.t;
        let place = place_name(cx, &self.place, t.choose_folder.trim_end_matches('…'));
        cx.ui.set_text(self.place_button, &place);
        let running = self.running();
        cx.ui
            .set_text(self.go, if running { t.cancel } else { t.analyze });
        cx.ui.set_enabled(self.go, running || self.place.is_some());
        cx.ui.set_enabled(self.pause, running);
        let paused = self.task.as_ref().is_some_and(|t| t.job.paused());
        cx.ui
            .set_text(self.pause, if paused { t.resume } else { t.pause });
        let ready = self.done.is_some() && self.export_task.is_none();
        cx.ui.set_enabled(self.export, ready);
        for (id, tab) in self.tabs.iter().zip(TABS) {
            let selected = tab == self.tab;
            cx.ui.set_kind(*id, Kind::Tab { selected });
        }
    }
    pub fn running(&self) -> bool {
        self.task.is_some()
    }
    pub fn busy(&self) -> bool {
        let working = self.task.as_ref().is_some_and(|t| !t.job.paused());
        self.stale || working || self.export_task.is_some()
    }
    pub fn layout(&mut self, cx: &mut Cx, area: Rect) {
        cx.ui.set_bounds(self.page, area);
        if !area.valid() {
            return;
        }
        let a = area.inset(14.);
        let ui = &mut *cx.ui;
        let wide = |ui: &Ui, id| width(ui.text(id).unwrap_or_default());
        let mut l = Line::new(a, a.y, 34.);
        let w = wide(ui, self.place_button).clamp(140., 260.);
        l.left(ui, self.place_button, w);
        let w = wide(ui, self.export);
        l.right(ui, self.export, w);
        l.right(ui, self.pause, 88.);
        l.right(ui, self.go, 92.);
        l.rest(ui, self.filter);
        let mut l = Line::new(a, a.y + 44., 28.);
        for id in self.tabs {
            let w = wide(ui, id);
            l.left(ui, id, w);
        }
        ui.set_bounds(self.info, Rect::new(a.x, a.y + 78., a.w, 20.));
        let top = a.y + 104.;
        let body = Rect::new(a.x, top, a.w, (a.y + a.h - top).max(0.));
        let map = self.tab == Tab::Map;
        let show = |on: bool, r: Rect| if on { r } else { Rect::default() };
        self.table.layout(ui, show(!map, body));
        let up = Rect::new(a.x, top, 110., 26.);
        ui.set_bounds(self.up, show(map, up));
        let here = Rect::new(a.x + 120., top, (a.w - 120.).max(0.), 26.);
        ui.set_bounds(self.here, show(map, here));
        let canvas = Rect::new(a.x, top + 32., a.w, (body.h - 32. - 26.).max(0.));
        ui.set_bounds(self.map, show(map, canvas));
        let legend = Rect::new(a.x, canvas.y + canvas.h + 4., a.w, 22.);
        ui.set_bounds(self.legend, show(map, legend));
        self.plan(cx);
        self.draw(cx);
    }
    pub fn set_place(&mut self, cx: &mut Cx, place: Option<PathBuf>) {
        self.place = place;
        self.run(cx);
    }
    pub fn run(&mut self, cx: &mut Cx) {
        self.task = None;
        self.problem = None;
        let Some(place) = self.place.clone() else {
            return;
        };
        let text = cx
            .ui
            .text(self.filter)
            .unwrap_or_default()
            .trim()
            .to_owned();
        let filter = if text.is_empty() {
            None
        } else {
            match Query::parse(&text, Options::default()) {
                Ok(q) => Some(q),
                Err(Invalid::Regex(e) | Invalid::Size(e) | Invalid::Date(e)) => {
                    self.problem = Some(format!("{}: {e}", cx.t.disk_filter));
                    self.draw(cx);
                    return;
                }
            }
        };
        let core = cx.core.clone();
        let exclusions = Exclusions::new(&cx.set.exclusions);
        self.task = Some(Task::start(&cx.core.wake, move |job| {
            let start = Instant::now();
            let Some((store, scope)) = core.resolve(&place, true, &exclusions, job) else {
                return (!job.cancelled()).then_some(Outcome::Unreadable);
            };
            let x = store.index();
            let usage = Usage::new(&x, scope, filter.as_ref());
            let folders = usage.largest_folders(&x, 1000);
            let epoch = store.epoch();
            drop(x);
            Some(Outcome::Done(Box::new(Analysis {
                store,
                epoch,
                usage,
                folders,
                seconds: start.elapsed().as_secs_f64(),
            })))
        }));
        self.controls(cx);
        self.draw(cx);
    }
    pub fn cancel(&mut self, cx: &mut Cx) -> bool {
        if self.task.take().is_none() {
            return false;
        }
        self.controls(cx);
        self.draw(cx);
        true
    }
    pub fn poll(&mut self, cx: &mut Cx, visible: bool) -> bool {
        if let Some(e) = &self.export_task
            && !e.running()
        {
            let message = match e.take() {
                Some(Ok(path)) => format!("{}: {}", cx.t.exported, path.display()),
                Some(Err(e)) => format!("{}: {e}", cx.t.export_failed),
                None => cx.t.export_failed.into(),
            };
            self.export_task = None;
            cx.out.push(Action::Notice(message));
            self.controls(cx);
        }
        if let Some(task) = &self.task
            && !task.running()
        {
            match task.take().flatten() {
                Some(Outcome::Done(a)) => {
                    self.top = a.usage.scope;
                    self.open = HashSet::from([a.usage.scope]);
                    self.done = Some(Arc::from(a));
                    self.hovered = None;
                    self.table.top();
                }
                Some(Outcome::Unreadable) => {
                    self.done = None;
                    self.problem = Some(cx.t.not_found.into());
                }
                None => {}
            }
            self.task = None;
            self.controls(cx);
            self.plan(cx);
            self.draw(cx);
            return true;
        }
        if visible && (self.stale || self.task.is_some()) {
            if self.stale {
                self.plan(cx);
            }
            self.draw(cx);
            return true;
        }
        false
    }
    /// Rebuild tree rows and map cells from the analysis.
    fn plan(&mut self, cx: &mut Cx) {
        let Some(a) = self.done.clone() else {
            self.table.set_count(0);
            self.cells.clear();
            return;
        };
        let Some(x) = current(&a) else {
            // Entry numbers are void after a rebuild, or the index is busy.
            self.stale = a.epoch == a.store.epoch();
            if !self.stale {
                self.table.set_count(0);
                self.cells.clear();
            }
            return;
        };
        let u = &a.usage;
        let rows = match self.tab {
            Tab::Tree => {
                self.rows.clear();
                let mut stack = vec![(u.scope, 0u16, u.totals(&x, u.scope).allocated)];
                while let Some((id, depth, whole)) = stack.pop() {
                    self.rows.push((id, depth, whole));
                    if x.is_dir(id) && self.open.contains(&id) {
                        let whole = u.totals(&x, id).allocated;
                        let mut below = u.children(&x, id, self.order, self.descending);
                        below.reverse();
                        stack.extend(below.into_iter().map(|c| (c, depth + 1, whole)));
                    }
                }
                self.rows.len()
            }
            Tab::Files => u.largest.len(),
            Tab::Folders => a.folders.len(),
            Tab::Types => u.extensions.len(),
            Tab::Map => {
                let r = cx.ui.bounds(self.map).unwrap_or_default();
                let area = Area {
                    x: 0.,
                    y: 0.,
                    w: r.w,
                    h: r.h,
                };
                self.cells = u.treemap(&x, self.top, area, 5., 3000);
                0
            }
        };
        self.table.set_count(rows);
    }
    pub fn draw(&mut self, cx: &mut Cx) {
        let t = cx.t;
        let n = |v: u64| count(v, t.lang);
        let bytes = |v: u64| size(v, t.lang);
        self.stale = false;
        let Some(a) = self.done.clone() else {
            let line = match (&self.problem, &self.task) {
                (Some(p), _) => p.as_str(),
                (_, Some(_)) => t.analyzing,
                _ => t.disk_empty,
            };
            cx.ui.set_text(self.info, line);
            self.table.draw(cx.ui, |_, _, _| {});
            cx.ui.set_pieces(self.map, Vec::new());
            return;
        };
        let Some(x) = current(&a) else {
            if a.epoch == a.store.epoch() {
                self.stale = true;
            } else {
                cx.ui.set_text(self.info, t.outdated);
                self.table.set_count(0);
                self.table.draw(cx.ui, |_, _, _| {});
                cx.ui.set_pieces(self.map, Vec::new());
            }
            return;
        };
        let u = &a.usage;
        let total = u.totals(&x, u.scope);
        let mut line = if let Some(p) = &self.problem {
            p.clone()
        } else if self.task.is_some() {
            t.analyzing.into()
        } else {
            format!(
                "{} {} · {} {} · {} {} · {} {} · {:.2} s",
                t.on_disk,
                bytes(total.allocated),
                t.size,
                bytes(total.size),
                n(total.files.into()),
                t.files,
                n(total.folders.into()),
                t.folders,
                a.seconds
            )
        };
        for (v, name) in [
            (u64::from(u.denied), t.denied),
            (u64::from(u.excluded), t.excluded),
            (u.repeats() as u64, t.links),
        ] {
            if v > 0 {
                line += &format!(" · {} {name}", n(v));
            }
        }
        cx.ui.set_text(self.info, &line);

        let share = |out: &mut Vec<Piece>, r: Rect, part: u64, whole: u64| {
            let bar = Rect::new(r.x, r.h / 2. - 4., (r.w - 56.).max(0.), 8.);
            let done = bar.w * (part as f64 / whole.max(1) as f64).min(1.) as f32;
            out.push(Piece::fill(bar, 2., Paint(Ink::Secondary, 200)));
            out.push(Piece::fill(
                Rect::new(bar.x, bar.y, done, 8.),
                2.,
                Paint::ACCENT,
            ));
            let text = percent(part, whole, t.lang);
            out.push(Piece::text(r, text, 12., Paint::MUTED).aligned(Align::End));
        };
        let right = |r, text| Piece::text(r, text, TEXT, Paint::TEXT).aligned(Align::End);
        let (rows, open) = (&self.rows, &self.open);
        match self.tab {
            Tab::Map => self.draw_map(cx, &a, &x),
            Tab::Tree => self.table.draw(cx.ui, |row, cells, out| {
                let (id, depth, whole) = rows[row];
                let v = u.totals(&x, id);
                let folder = x.is_dir(id);
                let name = if id == u.scope {
                    let path = x.path(id).unwrap_or_default();
                    path.to_string_lossy().into_owned()
                } else {
                    x.name(id)
                };
                out.name = format!("{name}, {}, {} {}", bytes(v.allocated), v.files, t.files);
                let p = &mut out.pieces;
                let mut r = cells[0];
                let indent = (f32::from(depth) * 16.).min(r.w * 0.6);
                r.x += indent;
                if folder && v.files + v.folders > 0 {
                    let mark = if open.contains(&id) { "▾" } else { "▸" };
                    let r = Rect::new(r.x, 0., 14., r.h);
                    p.push(Piece::text(r, mark, TEXT, Paint::MUTED));
                }
                let w = 16. + look::icon(p, r.x + 16., r.h, folder);
                r.x += w;
                r.w = (r.w - indent - w).max(0.);
                p.push(Piece::text(r, name, TEXT, Paint::TEXT));
                share(p, cells[1], v.allocated, whole);
                p.push(right(cells[2], bytes(v.allocated)));
                p.push(right(cells[3], bytes(v.size)));
                p.push(right(
                    cells[4],
                    if folder {
                        n(v.files.into())
                    } else {
                        String::new()
                    },
                ));
                let modified = date(x.modified(id));
                p.push(Piece::text(cells[5], modified, TEXT, Paint::MUTED));
            }),
            Tab::Files | Tab::Folders => {
                let list = if self.tab == Tab::Files {
                    &u.largest
                } else {
                    &a.folders
                };
                self.table.draw(cx.ui, |row, cells, out| {
                    let id = list[row];
                    if !x.alive(id) {
                        out.pieces
                            .push(Piece::text(cells[0], "–", TEXT, Paint::MUTED));
                        return;
                    }
                    let v = u.totals(&x, id);
                    let name = x.name(id);
                    let place = x.path(x.parent(id)).unwrap_or_default();
                    let place = place.to_string_lossy();
                    out.name = format!("{name}, {}, {place}", bytes(v.allocated));
                    let p = &mut out.pieces;
                    let mut r = cells[0];
                    let w = look::icon(p, r.x, r.h, x.is_dir(id));
                    r.x += w;
                    r.w = (r.w - w).max(0.);
                    p.push(Piece::text(r, name, TEXT, Paint::TEXT));
                    p.push(Piece::text(cells[1], place, TEXT, Paint::MUTED));
                    share(p, cells[2], v.allocated, total.allocated);
                    p.push(right(cells[3], bytes(v.allocated)));
                    p.push(right(cells[4], bytes(v.size)));
                    let modified = date(x.modified(id));
                    p.push(Piece::text(cells[5], modified, TEXT, Paint::MUTED));
                })
            }
            Tab::Types => self.table.draw(cx.ui, |row, cells, out| {
                let e = &u.extensions[row];
                let name = if e.name.is_empty() {
                    t.no_extension.into()
                } else {
                    format!(".{}", e.name)
                };
                let v = e.totals;
                out.name = format!("{name}, {}, {} {}", bytes(v.allocated), v.files, t.files);
                let p = &mut out.pieces;
                p.push(Piece::text(cells[0], name, TEXT, Paint::TEXT));
                share(p, cells[1], v.allocated, total.allocated);
                p.push(right(cells[2], bytes(v.allocated)));
                p.push(right(cells[3], bytes(v.size)));
                p.push(right(cells[4], n(v.files.into())));
            }),
        }
    }
    fn draw_map(&mut self, cx: &mut Cx, a: &Analysis, x: &Index) {
        let theme = cx.ui.theme;
        let mut p = Vec::with_capacity(self.cells.len() * 2);
        for c in &self.cells {
            if !x.alive(c.id) {
                continue;
            }
            let r = Rect::new(c.area.x, c.area.y, c.area.w, c.area.h);
            let face = r.inset(1.);
            let hovered = self.hovered == Some(c.id);
            let name = x.name(c.id);
            if c.folder {
                let paint = if hovered {
                    Paint::ACCENT
                } else {
                    Paint(Ink::Foreground, 45)
                };
                p.push(Piece::fill(face, 3., paint));
                p.push(Piece::fill(face.inset(1.), 2., Paint(Ink::Surface, 255)));
                if r.h > 44. && r.w > 60. {
                    let text = Rect::new(r.x + 6., r.y + 2., r.w - 12., 16.);
                    p.push(Piece::text(text, name, 11., Paint::TEXT));
                }
            } else {
                if hovered {
                    p.push(Piece::fill(r, 2., Paint::TEXT));
                }
                let class = Class::of(&x.folded(c.id));
                p.push(Piece::fill(face, 2., Paint(class.ink(&theme), 255)));
                if r.h > 22. && r.w > 70. {
                    // A plate keeps the text in a readable text color.
                    let plate = Rect::new(r.x + 3., r.y + 3., r.w - 6., 15.);
                    p.push(Piece::fill(plate, 2., Paint(Ink::Surface, 215)));
                    let text = Rect::new(plate.x + 4., plate.y, plate.w - 8., plate.h);
                    p.push(Piece::text(text, name, 11., Paint::TEXT));
                }
            }
        }
        cx.ui.set_pieces(self.map, p);
        let shown = self.hovered.filter(|&id| x.alive(id)).unwrap_or(self.top);
        let path = x.path(shown).unwrap_or_default();
        let v = a.usage.totals(x, shown);
        let whole = a.usage.totals(x, a.usage.scope).allocated;
        let line = format!(
            "{} · {} · {}",
            path.display(),
            size(v.allocated, cx.t.lang),
            percent(v.allocated, whole, cx.t.lang)
        );
        cx.ui.set_text(self.here, &line);
        cx.ui
            .set_text(self.map, &format!("{}: {line}", cx.t.tab_map));
        cx.ui.set_enabled(self.up, self.top != a.usage.scope);
        let mut p = Vec::new();
        let mut left = 0.;
        for class in Class::ALL {
            let name = class.label(cx.t);
            let mark = Rect::new(left, 6., 10., 10.);
            p.push(Piece::fill(mark, 2., Paint(class.ink(&theme), 255)));
            let w = name.chars().count() as f32 * 7.5 + 8.;
            let text = Rect::new(left + 16., 0., w, 22.);
            p.push(Piece::text(text, name, 12., Paint::MUTED));
            left += w + 28.;
        }
        cx.ui.set_pieces(self.legend, p);
        let names: Vec<_> = Class::ALL.iter().map(|c| c.label(cx.t)).collect();
        cx.ui.set_text(self.legend, &names.join(", "));
    }
    /// Innermost cell at the pointer.
    fn cell(&self, ui: &Ui, x: f32, y: f32) -> Option<Entry> {
        let r = ui.bounds(self.map).filter(|r| r.contains(x, y))?;
        let (x, y) = (x - r.x, y - r.y);
        let hit = |c: &&Cell| {
            let a = c.area;
            Rect::new(a.x, a.y, a.w, a.h).contains(x, y)
        };
        self.cells
            .iter()
            .filter(hit)
            .max_by_key(|c| c.depth)
            .map(|c| c.id)
    }
    pub fn hover(&mut self, cx: &mut Cx, x: f32, y: f32) -> bool {
        if self.tab != Tab::Map {
            return false;
        }
        let over = if cx.ui.hovered() == Some(self.map) {
            self.cell(cx.ui, x, y)
        } else {
            None
        };
        if over == self.hovered {
            return false;
        }
        self.hovered = over;
        self.draw(cx);
        true
    }
    pub fn go_up(&mut self, cx: &mut Cx) -> bool {
        let Some(a) = self.done.clone() else {
            return false;
        };
        if self.tab != Tab::Map || self.top == a.usage.scope {
            return false;
        }
        let Some(x) = current(&a) else { return false };
        self.top = x.parent(self.top);
        drop(x);
        self.hovered = None;
        self.plan(cx);
        self.draw(cx);
        true
    }
    /// Expand or collapse the selected folder with the arrow keys.
    pub fn fold(&mut self, cx: &mut Cx, open: bool) -> bool {
        let Some(row) = self.table.selected().filter(|_| self.tab == Tab::Tree) else {
            return false;
        };
        let (id, depth, _) = self.rows[row];
        if open {
            self.open.insert(id);
        } else if !self.open.remove(&id) {
            // Already closed: go to the parent.
            let parent = self.rows[..row].iter().rposition(|r| r.1 < depth);
            if let Some(p) = parent {
                self.table.select(Some(p));
                self.table.reveal(p);
            }
        }
        self.plan(cx);
        self.draw(cx);
        true
    }
    fn selected(&self) -> Option<(PathBuf, bool)> {
        let a = self.done.as_ref()?;
        let row = self.table.selected();
        let id = match self.tab {
            Tab::Tree => self.rows.get(row?)?.0,
            Tab::Files => *a.usage.largest.get(row?)?,
            Tab::Folders => *a.folders.get(row?)?,
            Tab::Map => self.hovered.unwrap_or(self.top),
            Tab::Types => return None,
        };
        let x = current(a)?;
        x.alive(id).then(|| Some((x.path(id)?, x.is_dir(id))))?
    }
    pub fn activate(&mut self, cx: &mut Cx, id: Id, area: Rect) {
        if let Some(i) = self.tabs.iter().position(|&t| t == id) {
            self.tab = TABS[i];
            self.table.top();
            self.columns(cx);
            self.controls(cx);
            self.layout(cx, area);
        } else if id == self.place_button {
            let menu = place_menu(cx, Page::Disk, &self.place, false);
            cx.out.push(Action::Menu(menu, below(cx.ui, id), 260.));
        } else if id == self.go {
            if !self.cancel(cx) {
                self.run(cx);
            }
        } else if id == self.pause {
            if let Some(task) = &self.task {
                if task.job.paused() {
                    task.job.resume();
                } else {
                    task.job.pause();
                }
            }
            self.controls(cx);
        } else if id == self.up {
            self.go_up(cx);
        } else if id == self.export {
            let t = cx.t;
            let menu = [
                (Format::Csv, "CSV", false),
                (Format::Csv, "CSV", true),
                (Format::Json, "JSON", false),
                (Format::Json, "JSON", true),
            ]
            .map(|(format, name, files)| {
                let what = if files {
                    t.export_all
                } else {
                    t.export_folders
                };
                let item = MenuItem::new(format!("{name} · {what}"));
                (item, Action::Pick(PickFor::Export { format, files }))
            })
            .into();
            cx.out.push(Action::Menu(menu, below(cx.ui, id), 220.));
        } else if id == self.map {
            let Some((x, y)) = cx.ui.pointer() else {
                return;
            };
            let Some(mut target) = self.cell(cx.ui, x, y) else {
                return;
            };
            let Some(a) = self.done.clone() else { return };
            let Some(x) = current(&a) else { return };
            // Enter the outermost folder below the current one.
            while x.parent(target) != self.top && x.parent(target) != target {
                target = x.parent(target);
            }
            if x.is_dir(target) {
                self.top = target;
                self.hovered = None;
                drop(x);
                self.plan(cx);
                self.draw(cx);
            }
        } else {
            match self.table.event(id) {
                Some(TableEvent::Header(i)) if self.tab == Tab::Tree => {
                    let order = TREE[i];
                    let same = order == self.order;
                    self.descending = if same { !self.descending } else { i > 0 };
                    self.order = order;
                    self.show_order(cx);
                    self.table.top();
                    self.layout(cx, area);
                }
                Some(TableEvent::Row(row)) => {
                    self.table.select(Some(row));
                    let double = self.clicks.click(row);
                    if self.tab == Tab::Tree {
                        let folder = self.rows[row].0;
                        // The arrow and a double click both toggle.
                        let left = cx.ui.bounds(id).unwrap_or_default().x + 8.;
                        let arrow = left + f32::from(self.rows[row].1) * 16.;
                        let on_arrow = cx
                            .ui
                            .pointer()
                            .is_some_and(|(x, _)| (arrow - 3. ..arrow + 16.).contains(&x));
                        if on_arrow || double {
                            let open = !self.open.contains(&folder);
                            if open {
                                self.open.insert(folder);
                            } else {
                                self.open.remove(&folder);
                            }
                            self.plan(cx);
                        }
                    } else if double {
                        self.open(cx, true);
                    }
                    self.draw(cx);
                }
                _ => {}
            }
        }
    }
    pub fn open(&mut self, cx: &mut Cx, reveal: bool) {
        if let Some((path, _)) = self.selected() {
            cx.out.push(if reveal {
                Action::Reveal(path)
            } else {
                Action::Open(path)
            });
        }
    }
    pub fn copy(&mut self, cx: &mut Cx) -> bool {
        let Some((path, _)) = self.selected() else {
            return false;
        };
        cx.out
            .push(Action::Copy(path.to_string_lossy().into_owned()));
        true
    }
    pub fn context(&mut self, cx: &mut Cx, id: Option<Id>, at: (f32, f32)) {
        if let Some(id) = id
            && id != self.map
        {
            let Some(TableEvent::Row(row)) = self.table.event(id) else {
                return;
            };
            self.table.select(Some(row));
            self.draw(cx);
        }
        if let Some((path, folder)) = self.selected() {
            cx.out
                .push(Action::Menu(entry_menu(cx, path, folder), at, 300.));
        }
    }
    pub fn is_field(&self, id: Id) -> bool {
        id == self.filter
    }
    pub fn focus_target(&self) -> Id {
        self.filter
    }
    pub fn export(&mut self, cx: &mut Cx, folder: PathBuf, format: Format, files: bool) {
        let Some(a) = self.done.clone() else { return };
        self.export_task = Some(Task::start(&cx.core.wake, move |_| {
            write_report(&a, &folder, format, files)
        }));
        self.controls(cx);
    }
}
fn current(a: &Analysis) -> Option<std::sync::RwLockReadGuard<'_, Index>> {
    peek(&a.store).filter(|_| a.epoch == a.store.epoch())
}
fn write_report(a: &Analysis, folder: &Path, format: Format, files: bool) -> io::Result<PathBuf> {
    let extension = match format {
        Format::Csv => "csv",
        Format::Json => "json",
    };
    let stamp = time::format(time::now()).replace([' ', ':'], "-");
    // Never replace an existing file.
    let (path, file) = (1..100)
        .map(|i| {
            let n = if i == 1 {
                String::new()
            } else {
                format!("-{i}")
            };
            folder.join(format!("diskara-{stamp}{n}.{extension}"))
        })
        .find_map(|path| match std::fs::File::create_new(&path) {
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => None,
            r => Some(r.map(|f| (path, f))),
        })
        .unwrap_or_else(|| Err(io::ErrorKind::AlreadyExists.into()))?;
    let mut out = BufWriter::with_capacity(1 << 18, file);
    let result = {
        let x = a.store.index();
        if a.store.epoch() == a.epoch {
            a.usage.export(&x, format, files, &mut out)
        } else {
            Err(io::Error::other("the index was rebuilt"))
        }
    };
    match result.and_then(|_| out.flush()) {
        Ok(()) => Ok(path),
        Err(e) => {
            // An incomplete report is worse than none.
            drop(out);
            let _ = std::fs::remove_file(&path);
            Err(e)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use diskara_engine::{
        catalog::scan_folder,
        governor::{Governor, Job, Limits},
        index::ROOT,
    };

    #[test]
    fn reports_never_replace_files_and_reject_a_rebuilt_index() {
        let base = std::env::temp_dir().join(format!("diskara-report-{}", std::process::id()));
        let (tree, out) = (base.join("tree"), base.join("out"));
        std::fs::create_dir_all(&tree).unwrap();
        std::fs::create_dir_all(&out).unwrap();
        std::fs::write(tree.join("ğ.txt"), "12345").unwrap();
        let governor = Governor::new(Limits::default());
        let rules = Exclusions::default();
        let (store, _) = scan_folder(&tree, None, &governor, &rules, &Job::new());
        let usage = Usage::new(&store.index(), ROOT, None);
        let mut a = Analysis {
            epoch: store.epoch(),
            store,
            usage,
            folders: Vec::new(),
            seconds: 0.,
        };
        let mut paths = Vec::new();
        for _ in 0..3 {
            paths.push(write_report(&a, &out, Format::Csv, true).unwrap());
        }
        paths.sort();
        paths.dedup();
        assert_eq!(paths.len(), 3);
        let text = std::fs::read_to_string(&paths[0]).unwrap();
        assert!(
            text.lines().count() == 3 && text.contains("ğ.txt"),
            "{text}"
        );
        a.epoch += 1;
        assert!(write_report(&a, &out, Format::Json, true).is_err());
        assert_eq!(std::fs::read_dir(&out).unwrap().count(), 3);
        std::fs::remove_dir_all(&base).unwrap();
    }
}
