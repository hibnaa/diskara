//! Name search page.
use crate::{
    look::{
        self, Line, TEXT, button, count, date, field, fixed, flexible, label, size, toggle, width,
    },
    page::{Action, Cx, DoubleClick, Page, below, entry_menu, place_menu, place_name},
    shared::{Task, peek},
};
use diskara_engine::{
    catalog::Store,
    query::{self, Hit, Invalid, Key, Kinds, Options, Query},
    scan::Exclusions,
};
use diskara_platform::Medium;
use nativyra::*;
use std::{
    path::PathBuf,
    sync::Arc,
    time::{Duration, Instant},
};

struct Hits {
    /// With the epoch that the entry numbers belong to.
    stores: Vec<(Arc<Store>, u64)>,
    hits: Vec<Hit>,
    took: Duration,
}
enum Outcome {
    Found(Hits),
    Unreadable,
}
pub struct Files {
    pub page: Id,
    pub input: Id,
    place_button: Id,
    history: Id,
    case: Id,
    whole: Id,
    regex: Id,
    hidden: Id,
    kinds: Id,
    size: Id,
    date: Id,
    info: Id,
    pub table: Table,
    task: Option<Task<Option<Outcome>>>,
    found: Option<Hits>,
    options: Options,
    key: Key,
    descending: bool,
    pub place: Option<PathBuf>,
    problem: Option<String>,
    /// Sum of index revisions that the results include.
    revision: u64,
    finished: Instant,
    clicks: DoubleClick,
    /// Rows could not be drawn because an index was busy.
    pub stale: bool,
}
const COLUMNS: [Key; 5] = [Key::Name, Key::Path, Key::Size, Key::Modified, Key::Created];

impl Files {
    pub fn new(cx: &mut Cx) -> Self {
        let ui = &mut *cx.ui;
        let page = ui.group(Rect::default());
        let mut b = || button(ui, page, "");
        let (place_button, history) = (b(), b());
        let (case, whole, regex, hidden) = (b(), b(), b(), b());
        let (kinds, size, date) = (b(), b(), b());
        let info = label(ui, page, "");
        ui.set_live(info, true);
        let input = field(ui, page, "", cx.t.files_hint);
        let table = Table::new(ui, Some(page), 26.).unwrap();
        let mut s = Self {
            page,
            input,
            place_button,
            history,
            case,
            whole,
            regex,
            hidden,
            kinds,
            size,
            date,
            info,
            table,
            task: None,
            found: None,
            options: Options {
                skip_hidden: !cx.set.show_hidden,
                ..Default::default()
            },
            key: Key::Name,
            descending: false,
            place: None,
            problem: None,
            revision: 0,
            finished: Instant::now(),
            clicks: DoubleClick::default(),
            stale: false,
        };
        s.relabel(cx);
        s
    }
    pub fn relabel(&mut self, cx: &mut Cx) {
        let t = cx.t;
        look::hint_field(cx.ui, self.input, t.files_hint);
        for (id, text) in [
            (self.history, format!("{} ▾", t.history)),
            (self.case, t.case.into()),
            (self.whole, t.whole_name.into()),
            (self.regex, t.regex.into()),
            (self.hidden, t.hidden.into()),
            (self.size, format!("{} ▾", t.size)),
            (self.date, format!("{} ▾", t.modified)),
        ] {
            cx.ui.set_text(id, &text);
        }
        self.table.set_columns(
            cx.ui,
            vec![
                look::column(t.name, flexible(160., 2.)),
                look::column(t.folder, flexible(140., 3.)),
                look::column(t.size, fixed(92.)).aligned(Align::End),
                look::column(t.modified, fixed(136.)),
                look::column(t.created, fixed(136.)),
            ],
        );
        self.controls(cx);
    }
    fn controls(&mut self, cx: &mut Cx) {
        let kinds = match self.options.kinds {
            Kinds::All => cx.t.kinds_all,
            Kinds::Files => cx.t.kinds_files,
            Kinds::Folders => cx.t.kinds_folders,
        };
        cx.ui.set_text(self.kinds, &format!("{kinds} ▾"));
        let place = place_name(cx, &self.place, cx.t.all_disks);
        cx.ui.set_text(self.place_button, &place);
        let o = self.options;
        for (id, on) in [
            (self.case, o.case),
            (self.whole, o.whole),
            (self.regex, o.regex),
            (self.hidden, !o.skip_hidden),
        ] {
            toggle(cx.ui, id, on);
        }
        let column = COLUMNS.iter().position(|&k| k == self.key).unwrap();
        self.table.set_sort(cx.ui, Some((column, self.descending)));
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
        let w = wide(ui, self.history);
        l.right(ui, self.history, w);
        let w = wide(ui, self.place_button).clamp(120., 240.);
        l.right(ui, self.place_button, w);
        l.rest(ui, self.input);
        let mut l = Line::new(a, a.y + 42., 28.);
        for id in [
            self.case,
            self.whole,
            self.regex,
            self.hidden,
            self.kinds,
            self.size,
            self.date,
        ] {
            let w = wide(ui, id);
            l.left(ui, id, w);
        }
        let info = Rect::new(a.x, a.y + 76., a.w, 20.);
        ui.set_bounds(self.info, info);
        let top = a.y + 100.;
        let r = Rect::new(a.x, top, a.w, (a.y + a.h - top).max(0.));
        self.table.layout(ui, r);
        self.draw(cx);
    }
    fn revision(&self, cx: &Cx) -> u64 {
        let stores = cx.core.catalog.stores();
        stores.iter().map(|s| s.revision()).sum::<u64>() + stores.len() as u64
    }
    pub fn run(&mut self, cx: &mut Cx) {
        self.task = None;
        self.problem = None;
        let text = cx.ui.text(self.input).unwrap_or_default().to_owned();
        if text.trim().is_empty() && self.place.is_none() {
            self.found = None;
            self.table.set_count(0);
            self.draw(cx);
            return;
        }
        let q = match Query::parse(&text, self.options) {
            Ok(q) => q,
            Err(e) => {
                self.problem = Some(match e {
                    Invalid::Regex(s) => format!("{}: {s}", cx.t.bad_regex),
                    Invalid::Size(s) => format!("{}: {s}", cx.t.bad_size),
                    Invalid::Date(s) => format!("{}: {s}", cx.t.bad_date),
                });
                self.draw(cx);
                return;
            }
        };
        self.revision = self.revision(cx);
        let core = cx.core.clone();
        let (place, key, descending) = (self.place.clone(), self.key, self.descending);
        let exclusions = Exclusions::new(&cx.set.exclusions);
        self.task = Some(Task::start(&cx.core.wake, move |job| {
            let start = Instant::now();
            let (stores, scope) = match place {
                None => (core.catalog.stores(), None),
                Some(p) => match core.resolve(&p, false, &exclusions, job) {
                    Some((s, id)) => (vec![s], Some(id)),
                    None if job.cancelled() => return None,
                    None => return Some(Outcome::Unreadable),
                },
            };
            let workers = core.governor.workers(Medium::Nvme);
            let mut hits = Vec::new();
            let guards: Vec<_> = stores.iter().map(|s| s.index()).collect();
            let epochs: Vec<u64> = stores.iter().map(|s| s.epoch()).collect();
            for (i, x) in guards.iter().enumerate() {
                let found = q.search(x, scope, workers, job)?;
                hits.extend(found.into_iter().map(|id| Hit::new(i as u32, id)));
            }
            let indexes: Vec<_> = guards.iter().map(|g| &**g).collect();
            query::sort(&indexes, &mut hits, key, descending, workers);
            drop(guards);
            Some(Outcome::Found(Hits {
                stores: stores.into_iter().zip(epochs).collect(),
                hits,
                took: start.elapsed(),
            }))
        }));
    }
    pub fn busy(&self) -> bool {
        self.stale || self.task.is_some()
    }
    /// Take finished results and follow index changes.
    pub fn poll(&mut self, cx: &mut Cx, visible: bool) -> bool {
        if let Some(task) = &self.task
            && !task.running()
        {
            let outcome = task.take().flatten();
            self.task = None;
            self.finished = Instant::now();
            match outcome {
                Some(Outcome::Found(new)) => {
                    let selected = self.selected_hit();
                    self.table.set_count(new.hits.len());
                    let row = selected.and_then(|(store, hit)| {
                        let (i, _) = new
                            .stores
                            .iter()
                            .enumerate()
                            .find(|(_, s)| Arc::ptr_eq(&s.0, &store.0) && s.1 == store.1)?;
                        let hit = Hit::new(i as u32, hit.id());
                        new.hits.iter().position(|&h| h == hit)
                    });
                    self.table.select(row);
                    self.found = Some(new);
                }
                Some(Outcome::Unreadable) => {
                    self.found = None;
                    self.table.set_count(0);
                    self.problem = Some(cx.t.not_found.into());
                }
                None => {}
            }
            self.draw(cx);
            return true;
        }
        if visible
            && self.task.is_none()
            && self.found.is_some()
            && self.revision(cx) != self.revision
        {
            // Repeated searches may use a few percent of the time at most.
            let took = self.found.as_ref().map_or(Duration::ZERO, |f| f.took);
            if self.finished.elapsed() > (took * 30).max(Duration::from_secs(2)) {
                self.run(cx);
            }
        }
        if self.stale && visible {
            self.draw(cx);
            return true;
        }
        false
    }
    fn selected_hit(&self) -> Option<((Arc<Store>, u64), Hit)> {
        let f = self.found.as_ref()?;
        let hit = *f.hits.get(self.table.selected()?)?;
        Some((f.stores[hit.volume()].clone(), hit))
    }
    fn selected(&self) -> Option<(PathBuf, bool)> {
        let ((store, epoch), hit) = self.selected_hit()?;
        let x = store.index();
        (store.epoch() == epoch && x.alive(hit.id()))
            .then(|| Some((x.path(hit.id())?, x.is_dir(hit.id()))))?
    }
    pub fn draw(&mut self, cx: &mut Cx) {
        let t = cx.t;
        self.stale = false;
        let line = if let Some(p) = &self.problem {
            p.clone()
        } else if let Some(f) = &self.found {
            format!(
                "{} {} · {:.0} ms",
                count(f.hits.len() as u64, t.lang),
                t.results,
                f.took.as_secs_f64() * 1000.
            )
        } else if self.task.is_some() {
            t.searching.into()
        } else {
            t.files_empty.into()
        };
        cx.ui.set_text(self.info, &line);
        let Some(f) = &self.found else {
            self.table.set_count(0);
            self.table.draw(cx.ui, |_, _, _| {});
            return;
        };
        let guards: Vec<_> = f.stores.iter().map(|s| peek(&s.0)).collect();
        if guards.iter().any(Option::is_none) {
            self.stale = true;
            return;
        }
        let current: Vec<bool> = f.stores.iter().map(|s| s.0.epoch() == s.1).collect();
        self.table.draw(cx.ui, |row, cells, out| {
            let hit = f.hits[row];
            let (v, id) = (hit.volume(), hit.id());
            let x = guards[v].as_ref().unwrap();
            if !current[v] || !x.alive(id) {
                // Deleted meanwhile. The next search removes the row.
                out.pieces
                    .push(Piece::text(cells[0], "–", TEXT, Paint::MUTED));
                return;
            }
            let name = x.name(id);
            let folder = x.is_dir(id);
            let place = x.path(x.parent(id)).unwrap_or_default();
            let place = place.to_string_lossy();
            let bytes = if folder {
                String::new()
            } else {
                size(x.size(id), t.lang)
            };
            let (modified, created) = (date(x.modified(id)), date(x.created(id)));
            out.name = format!("{name}, {place}, {bytes}, {modified}");
            let p = &mut out.pieces;
            let mut r = cells[0];
            let w = look::icon(p, r.x, r.h, folder);
            r.x += w;
            r.w = (r.w - w).max(0.);
            p.push(Piece::text(r, name, TEXT, Paint::TEXT));
            p.push(Piece::text(cells[1], place, TEXT, Paint::MUTED));
            p.push(Piece::text(cells[2], bytes, TEXT, Paint::TEXT).aligned(Align::End));
            p.push(Piece::text(cells[3], modified, TEXT, Paint::MUTED));
            p.push(Piece::text(cells[4], created, TEXT, Paint::MUTED));
        });
    }
    pub fn set_place(&mut self, cx: &mut Cx, place: Option<PathBuf>) {
        self.place = place;
        self.table.top();
        self.controls(cx);
        self.run(cx);
    }
    pub fn set_kinds(&mut self, cx: &mut Cx, kinds: Kinds) {
        self.options.kinds = kinds;
        self.controls(cx);
        self.run(cx);
    }
    pub fn set_query(&mut self, cx: &mut Cx, text: &str) {
        cx.ui.set_text(self.input, text);
        self.edited(cx);
    }
    pub fn edited(&mut self, cx: &mut Cx) {
        self.table.top();
        self.run(cx);
    }
    pub fn set_filter(&mut self, cx: &mut Cx, key: &str, value: &str) {
        let text = cx.ui.text(self.input).unwrap_or_default();
        let new = with_filter(text, key, value);
        if self.options.regex {
            // Filters are not part of a regular expression.
            self.options.regex = false;
            self.controls(cx);
        }
        self.set_query(cx, &new);
    }
    fn remember(&self, cx: &mut Cx) {
        let text = cx.ui.text(self.input).unwrap_or_default().to_owned();
        cx.set.remember(&text);
    }
    pub fn activate(&mut self, cx: &mut Cx, id: Id) {
        let t = cx.t;
        let o = &mut self.options;
        let flags = [
            (self.case, &mut o.case),
            (self.whole, &mut o.whole),
            (self.regex, &mut o.regex),
            (self.hidden, &mut o.skip_hidden),
        ];
        let flag = flags.into_iter().find(|f| f.0 == id);
        if let Some((_, flag)) = flag {
            *flag = !*flag;
            cx.set.show_hidden = !self.options.skip_hidden;
            self.controls(cx);
            self.run(cx);
            return;
        }
        let menu = if id == self.place_button {
            place_menu(cx, Page::Files, &self.place, true)
        } else if id == self.kinds {
            [
                (Kinds::All, t.kinds_all),
                (Kinds::Files, t.kinds_files),
                (Kinds::Folders, t.kinds_folders),
            ]
            .map(|(k, name)| {
                let item = MenuItem::new(name).checked(k == self.options.kinds);
                (item, Action::Kinds(k))
            })
            .into()
        } else if id == self.size {
            [t.any, "> 1 MB", "> 10 MB", "> 100 MB", "> 1 GB"]
                .into_iter()
                .zip(["", ">1mb", ">10mb", ">100mb", ">1gb"])
                .map(|(name, v)| (MenuItem::new(name), Action::Filter("size:", v)))
                .collect()
        } else if id == self.date {
            [t.any, t.today, t.week, t.month, t.year]
                .into_iter()
                .zip(["", "today", "week", "month", "year"])
                .map(|(name, v)| (MenuItem::new(name), Action::Filter("dm:", v)))
                .collect()
        } else if id == self.history {
            let mut items: Vec<_> = cx
                .set
                .history
                .iter()
                .take(12)
                .map(|q| (MenuItem::new(q.as_str()), Action::Query(q.clone())))
                .collect();
            if items.is_empty() {
                let none = MenuItem::new(t.history_empty).enabled(false);
                items.push((none, Action::Save));
            } else {
                items.push((MenuItem::new(t.history_clear), Action::ClearHistory));
            }
            items
        } else {
            match self.table.event(id) {
                Some(TableEvent::Header(i)) => {
                    // Sizes and dates start with the largest and latest.
                    let same = self.key == COLUMNS[i];
                    self.descending = if same { !self.descending } else { i >= 2 };
                    self.key = COLUMNS[i];
                    self.controls(cx);
                    self.run(cx);
                }
                Some(TableEvent::Row(row)) => {
                    self.table.select(Some(row));
                    self.draw(cx);
                    if self.clicks.click(row) {
                        self.open(cx, false);
                    }
                }
                None => {}
            }
            return;
        };
        let at = below(cx.ui, id);
        cx.out.push(Action::Menu(menu, at, 250.));
    }
    /// Open the selected entry or its folder.
    pub fn open(&mut self, cx: &mut Cx, reveal: bool) {
        self.remember(cx);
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
        self.remember(cx);
        cx.out
            .push(Action::Copy(path.to_string_lossy().into_owned()));
        true
    }
    pub fn context(&mut self, cx: &mut Cx, id: Option<Id>, at: (f32, f32)) {
        if let Some(id) = id {
            let Some(TableEvent::Row(row)) = self.table.event(id) else {
                return;
            };
            self.table.select(Some(row));
            self.draw(cx);
        }
        if let Some((path, folder)) = self.selected() {
            self.remember(cx);
            cx.out
                .push(Action::Menu(entry_menu(cx, path, folder), at, 300.));
        }
    }
}

/// Replace all `key` filters of a query. An empty value only removes them.
fn with_filter(text: &str, key: &str, value: &str) -> String {
    let mut out = String::new();
    let mut quoted = false;
    for token in text.split(' ').filter(|t| !t.is_empty()) {
        let inside = quoted;
        quoted ^= token.matches('"').count() % 2 == 1;
        if !inside && token.to_lowercase().starts_with(key) {
            continue;
        }
        out.push_str(token);
        out.push(' ');
    }
    if !value.is_empty() {
        out.push_str(key);
        out.push_str(value);
    }
    out.trim_end().into()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn filters_replace_only_their_own_kind() {
        assert_eq!(with_filter("", "size:", ">1mb"), "size:>1mb");
        let q = "rapor SIZE:>1gb ext:pdf \"a size:1 b\"";
        assert_eq!(
            with_filter(q, "size:", "<5"),
            "rapor ext:pdf \"a size:1 b\" size:<5"
        );
        assert_eq!(with_filter("size:>1mb x", "size:", ""), "x");
        assert!(Query::parse(&with_filter(q, "dm:", "week"), Options::default()).is_ok());
    }
}
