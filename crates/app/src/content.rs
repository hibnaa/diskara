//! Content search page.
use crate::{
    look::{self, Line, TEXT, button, count, field, fixed, flexible, label, toggle, width},
    page::{Action, Cx, DoubleClick, Page, below, entry_menu, place_menu, place_name},
    shared::{Task, lock},
};
use diskara_engine::{
    content::{self, Found, MAX_LINES, Matcher, Request},
    index::ROOT,
    query::Invalid,
    scan::Exclusions,
    text::Encoding,
};
use nativyra::*;
use std::{
    collections::HashSet,
    path::PathBuf,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

const CONTEXT: usize = 4;
const LINE: f32 = 20.;
type Preview = Option<Vec<(u64, String)>>;

pub struct Content {
    pub page: Id,
    pub input: Id,
    place_button: Id,
    go: Id,
    pause: Id,
    extensions: Id,
    excludes: Id,
    case: Id,
    word: Id,
    regex: Id,
    gitignore: Id,
    hidden: Id,
    encoding: Id,
    limit: Id,
    info: Id,
    progress: Id,
    pub table: Table,
    preview_title: Id,
    preview: Table,
    request: Request,
    pub place: Option<PathBuf>,
    task: Option<Task<bool>>,
    started: Instant,
    took: Duration,
    found: Arc<Mutex<Found>>,
    /// First table row of each file, then the total.
    starts: Vec<usize>,
    closed: HashSet<usize>,
    problem: Option<String>,
    preview_task: Option<Task<Preview>>,
    lines: Preview,
    /// File and line shown in the preview.
    shown: Option<(usize, usize)>,
    clicks: DoubleClick,
}

impl Content {
    pub fn new(cx: &mut Cx) -> Self {
        let ui = &mut *cx.ui;
        let page = ui.group(Rect::default());
        let mut b = || button(ui, page, "");
        let (place_button, go, pause) = (b(), b(), b());
        let (case, word, regex, gitignore, hidden) = (b(), b(), b(), b(), b());
        let (encoding, limit) = (b(), b());
        ui.set_style(go, Style::Accent);
        let info = label(ui, page, "");
        ui.set_live(info, true);
        let progress = label(ui, page, "");
        let input = field(ui, page, "", cx.t.content_hint);
        let extensions = field(ui, page, "", cx.t.extensions_hint);
        let excludes = field(ui, page, "", cx.t.excludes_hint);
        let table = Table::new(ui, Some(page), 24.).unwrap();
        let preview_title = label(ui, page, "");
        let preview = Table::new(ui, Some(page), LINE).unwrap();
        let mut s = Self {
            page,
            input,
            place_button,
            go,
            pause,
            extensions,
            excludes,
            case,
            word,
            regex,
            gitignore,
            hidden,
            encoding,
            limit,
            info,
            progress,
            table,
            preview_title,
            preview,
            request: Request::default(),
            place: None,
            task: None,
            started: Instant::now(),
            took: Duration::ZERO,
            found: Arc::default(),
            starts: vec![0],
            closed: HashSet::new(),
            problem: None,
            preview_task: None,
            lines: None,
            shown: None,
            clicks: DoubleClick::default(),
        };
        s.relabel(cx);
        s
    }
    pub fn relabel(&mut self, cx: &mut Cx) {
        let t = cx.t;
        look::hint_field(cx.ui, self.input, t.content_hint);
        look::hint_field(cx.ui, self.extensions, t.extensions_hint);
        look::hint_field(cx.ui, self.excludes, t.excludes_hint);
        for (id, text) in [
            (self.case, t.case),
            (self.word, t.whole_word),
            (self.regex, t.regex),
            (self.gitignore, t.gitignore),
            (self.hidden, t.hidden),
        ] {
            cx.ui.set_text(id, text);
        }
        let plain = |w| Column::new("", w).fixed_order();
        self.table
            .set_columns(cx.ui, vec![plain(flexible(100., 1.))]);
        self.preview
            .set_columns(cx.ui, vec![plain(fixed(64.)), plain(flexible(100., 1.))]);
        self.controls(cx);
    }
    fn controls(&mut self, cx: &mut Cx) {
        let t = cx.t;
        let r = &self.request;
        for (id, on) in [
            (self.case, r.case),
            (self.word, r.whole_word),
            (self.regex, r.regex),
            (self.gitignore, r.gitignore),
            (self.hidden, !r.skip_hidden),
        ] {
            toggle(cx.ui, id, on);
        }
        let place = place_name(cx, &self.place, t.all_disks);
        cx.ui.set_text(self.place_button, &place);
        let name = encoding_name(r.encoding, t.automatic);
        cx.ui
            .set_text(self.encoding, &format!("{}: {name} ▾", t.encoding));
        let limit = match r.max_file_size {
            0 => t.unlimited.into(),
            n => look::size(n, t.lang),
        };
        cx.ui
            .set_text(self.limit, &format!("{}: {limit} ▾", t.size_limit));
        let running = self.running();
        cx.ui
            .set_text(self.go, if running { t.cancel } else { t.search });
        cx.ui.set_enabled(self.pause, running);
        let paused = self.task.as_ref().is_some_and(|t| t.job.paused());
        cx.ui
            .set_text(self.pause, if paused { t.resume } else { t.pause });
    }
    pub fn running(&self) -> bool {
        self.task.is_some()
    }
    pub fn busy(&self) -> bool {
        self.task.as_ref().is_some_and(|t| !t.job.paused()) || self.preview_task.is_some()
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
        l.right(ui, self.pause, 88.);
        l.right(ui, self.go, 80.);
        let w = wide(ui, self.place_button).clamp(120., 240.);
        l.right(ui, self.place_button, w);
        l.rest(ui, self.input);
        let mut l = Line::new(a, a.y + 42., 28.);
        for id in [
            self.case,
            self.word,
            self.regex,
            self.gitignore,
            self.hidden,
        ] {
            let w = wide(ui, id);
            l.left(ui, id, w);
        }
        let mut l = Line::new(a, a.y + 78., 30.);
        for id in [self.limit, self.encoding] {
            let w = wide(ui, id);
            l.right(ui, id, w);
        }
        let half = ((a.w - 2. * 190. - 24.) / 2.).max(80.);
        l.left(ui, self.extensions, half);
        l.rest(ui, self.excludes);
        ui.set_bounds(self.info, Rect::new(a.x, a.y + 116., a.w, 20.));
        ui.set_bounds(self.progress, Rect::new(a.x, a.y + 138., a.w, 3.));
        let top = a.y + 146.;
        let panel = (2 * CONTEXT + 1) as f32 * LINE;
        let show = self.shown.is_some() && a.h > 146. + panel + 120.;
        let below = if show { panel + 28. } else { 0. };
        let r = Rect::new(a.x, top, a.w, (a.y + a.h - top - below).max(0.));
        self.table.layout(ui, r);
        let title = Rect::new(a.x, r.y + r.h + 6., a.w, 20.);
        let lines = Rect::new(a.x, title.y + 22., a.w, panel);
        let hide = |r| if show { r } else { Rect::default() };
        ui.set_bounds(self.preview_title, hide(title));
        self.preview.layout(ui, hide(lines));
        self.draw(cx);
    }
    pub fn set_place(&mut self, cx: &mut Cx, place: Option<PathBuf>) {
        self.place = place;
        self.controls(cx);
        // Continue with the same text in the new place.
        if !cx.ui.text(self.input).unwrap_or_default().is_empty() {
            self.run(cx);
        }
    }
    pub fn set_encoding(&mut self, cx: &mut Cx, encoding: Encoding) {
        self.request.encoding = encoding;
        self.controls(cx);
    }
    pub fn set_limit(&mut self, cx: &mut Cx, bytes: u64) {
        self.request.max_file_size = bytes;
        self.controls(cx);
    }
    fn reset(&mut self) {
        self.task = None;
        self.preview_task = None;
        self.found = Arc::default();
        self.starts = vec![0];
        self.closed.clear();
        self.lines = None;
        self.shown = None;
        self.problem = None;
        self.table.top();
        self.table.set_count(0);
    }
    pub fn run(&mut self, cx: &mut Cx) {
        self.reset();
        let list = |id| -> Vec<String> {
            let text = cx.ui.text(id).unwrap_or_default();
            text.split([',', ';'])
                .map(|s| s.trim().to_owned())
                .filter(|s| !s.is_empty())
                .collect()
        };
        let mut r = self.request.clone();
        r.text = cx.ui.text(self.input).unwrap_or_default().to_owned();
        r.extensions = list(self.extensions)
            .iter()
            .map(|e| e.trim_start_matches(['*', '.']).to_lowercase())
            .collect();
        r.exclusions = Exclusions::new(list(self.excludes));
        if r.text.is_empty() {
            self.controls(cx);
            self.draw(cx);
            return;
        }
        if let Err(Invalid::Regex(e) | Invalid::Size(e) | Invalid::Date(e)) = Matcher::new(&r) {
            self.problem = Some(format!("{}: {e}", cx.t.bad_regex));
            self.controls(cx);
            self.draw(cx);
            return;
        }
        let (core, found) = (cx.core.clone(), self.found.clone());
        let place = self.place.clone();
        let exclusions = Exclusions::new(&cx.set.exclusions);
        self.started = Instant::now();
        self.task = Some(Task::start(&cx.core.wake, move |job| {
            let places: Vec<PathBuf> = match place {
                Some(p) => vec![p],
                None => {
                    let stores = core.catalog.stores();
                    stores.iter().map(|s| s.volume.root.clone()).collect()
                }
            };
            let mut any = false;
            for place in places {
                let Some((store, id)) = core.resolve(&place, true, &exclusions, job) else {
                    continue;
                };
                any = true;
                debug_assert!(id == ROOT || store.index().alive(id));
                let medium = store.volume.medium;
                let g = &core.governor;
                let _ = content::search(store.shared(), id, &r, medium, g, job, &found);
                if job.cancelled() || lock(&found).lines >= MAX_LINES {
                    break;
                }
            }
            any
        }));
        self.controls(cx);
        self.draw(cx);
    }
    pub fn cancel(&mut self, cx: &mut Cx) -> bool {
        let Some(task) = &self.task else {
            return false;
        };
        // Results found so far stay.
        task.job.cancel();
        self.finish(cx);
        true
    }
    fn finish(&mut self, cx: &mut Cx) {
        self.took = self.started.elapsed();
        self.task = None;
        self.rows();
        self.controls(cx);
        self.draw(cx);
    }
    pub fn poll(&mut self, cx: &mut Cx, visible: bool) -> bool {
        let mut changed = false;
        if let Some(p) = &self.preview_task
            && !p.running()
        {
            self.lines = p.take().flatten();
            self.preview_task = None;
            changed = true;
        }
        if let Some(task) = &self.task {
            if !task.running() {
                if task.take() == Some(false) && !task.job.cancelled() {
                    self.problem = Some(cx.t.not_found.into());
                }
                self.finish(cx);
                return true;
            }
            changed = true;
            self.rows();
        }
        if changed && visible {
            self.draw(cx);
        }
        changed && visible
    }
    /// Extend the row map by files that were found since the last call.
    fn rows(&mut self) {
        let found = lock(&self.found);
        for i in self.starts.len() - 1..found.files.len() {
            let lines = if self.closed.contains(&i) {
                0
            } else {
                found.files[i].lines.len()
            };
            self.starts.push(self.starts[i] + 1 + lines);
        }
        self.table.set_count(*self.starts.last().unwrap());
    }
    /// File and line of a row. Headers have no line.
    fn at(starts: &[usize], row: usize) -> (usize, Option<usize>) {
        let file = starts.partition_point(|&s| s <= row) - 1;
        (file, (row - starts[file]).checked_sub(1))
    }
    pub fn draw(&mut self, cx: &mut Cx) {
        let t = cx.t;
        let found = lock(&self.found);
        let n = |v: u64| count(v, t.lang);
        let line = if let Some(p) = &self.problem {
            p.clone()
        } else if self.task.is_none() && found.searched == 0 && self.took.is_zero() {
            t.content_empty.into()
        } else if self.task.as_ref().is_some_and(|t| t.job.total() == 0) {
            t.preparing.into()
        } else {
            let took = match &self.task {
                Some(_) => self.started.elapsed(),
                None => self.took,
            };
            let mut s = format!(
                "{} {} · {} {} · {} {}",
                n(found.lines as u64),
                t.matches,
                n(found.files.len() as u64),
                t.in_files,
                n(found.searched),
                t.searched,
            );
            if let Some(task) = &self.task {
                s += &format!(" / {}", n(task.job.total()));
            }
            for (v, name) in [
                (found.binary, t.skipped_binary),
                (found.failed, t.unreadable),
            ] {
                if v > 0 {
                    s += &format!(" · {} {name}", n(v));
                }
            }
            if found.truncated {
                s += &format!(" · {}", t.truncated);
            }
            s + &format!(" · {:.1} s", took.as_secs_f64())
        };
        cx.ui.set_text(self.info, &line);
        let r = cx.ui.bounds(self.progress).unwrap_or_default();
        let part = self.task.as_ref().map(|t| {
            let j = &t.job;
            (j.done() as f64 / j.total().max(1) as f64).min(1.)
        });
        let bar = part.map_or(Vec::new(), |p| {
            let track = Rect::new(0., 0., r.w, r.h);
            let done = Rect::new(0., 0., r.w * p as f32, r.h);
            vec![
                Piece::fill(track, 1.5, Paint(Ink::Secondary, 255)),
                Piece::fill(done, 1.5, Paint::ACCENT),
            ]
        });
        cx.ui.set_pieces(self.progress, bar);
        cx.ui
            .set_kind(self.progress, Kind::Progress(part.unwrap_or(1.)));

        let starts = &self.starts;
        self.table.draw(cx.ui, |row, cells, out| {
            let (file, line) = Self::at(starts, row);
            let f = &found.files[file];
            let r = cells[0];
            let p = &mut out.pieces;
            let Some(line) = line else {
                let path = f.path.to_string_lossy();
                let hits = f.lines.len();
                out.name = format!("{path}, {hits} {}", t.matches);
                let line = Rect::new(0., 0., r.w + 16., r.h);
                p.push(Piece::fill(line, 3., Paint(Ink::Secondary, 110)));
                let w = look::icon(p, r.x, r.h, false);
                let text = Rect::new(r.x + w, 0., (r.w - w - 70.).max(0.), r.h);
                p.push(Piece::text(text, path, TEXT, Paint::TEXT));
                p.push(Piece::text(r, n(hits as u64), TEXT, Paint::MUTED).aligned(Align::End));
                return;
            };
            let l = &f.lines[line];
            out.name = format!("{}: {}", l.number, l.text);
            let number = Rect::new(r.x, 0., 60., r.h);
            p.push(
                Piece::text(number, l.number.to_string(), 12., Paint::MUTED).aligned(Align::End),
            );
            let text = Rect::new(r.x + 72., 0., (r.w - 72.).max(0.), r.h);
            p.push(Piece::text(text, &*l.text, TEXT, Paint::TEXT).marked(l.ranges.to_vec()));
        });
        let Some((file, line)) = self.shown else {
            return;
        };
        let f = &found.files[file];
        let number = f.lines[line].number;
        let title = format!("{}: {}:{number}", t.preview, f.path.display());
        cx.ui.set_text(self.preview_title, &title);
        let missing = [(number, t.preview_failed.to_owned())];
        let lines: &[_] = match &self.lines {
            Some(l) => l,
            None if self.preview_task.is_some() => &[],
            None => &missing,
        };
        self.preview.set_count(lines.len());
        self.preview.draw(cx.ui, |i, cells, out| {
            let (n, text) = &lines[i];
            out.name = format!("{n}: {text}");
            if *n == number {
                let all = Rect::new(0., 0., cells[1].x + cells[1].w + 8., LINE);
                out.pieces
                    .push(Piece::fill(all, 0., Paint(Ink::Accent, 40)));
            }
            let id = Piece::text(cells[0], n.to_string(), 12., Paint::MUTED);
            out.pieces.push(id.aligned(Align::End));
            out.pieces
                .push(Piece::text(cells[1], text.as_str(), TEXT, Paint::TEXT));
        });
    }
    /// Show the selected line with its surroundings.
    pub fn show(&mut self, cx: &mut Cx, area: Rect) {
        let place = self.table.selected().map(|r| Self::at(&self.starts, r));
        let Some((file, Some(line))) = place else {
            self.draw(cx);
            return;
        };
        if self.shown == Some((file, line)) {
            self.draw(cx);
            return;
        }
        let was_open = self.shown.replace((file, line)).is_some();
        let (path, encoding, l) = {
            let found = lock(&self.found);
            let f = &found.files[file];
            (f.path.clone(), f.encoding, f.lines[line].clone())
        };
        self.lines = None;
        self.preview_task = Some(Task::start(&cx.core.wake, move |_| {
            content::preview(&path, encoding, &l, CONTEXT).ok()
        }));
        if !was_open {
            self.layout(cx, area);
            if let Some(row) = self.table.selected() {
                self.table.reveal(row);
            }
        }
        self.draw(cx);
    }
    pub fn activate(&mut self, cx: &mut Cx, id: Id, area: Rect) {
        let r = &mut self.request;
        let flags = [
            (self.case, &mut r.case),
            (self.word, &mut r.whole_word),
            (self.regex, &mut r.regex),
            (self.gitignore, &mut r.gitignore),
            (self.hidden, &mut r.skip_hidden),
        ];
        let flag = flags.into_iter().find(|f| f.0 == id);
        if let Some((_, flag)) = flag {
            *flag = !*flag;
            self.controls(cx);
            return;
        }
        let t = cx.t;
        let menu = if id == self.place_button {
            place_menu(cx, Page::Content, &self.place, true)
        } else if id == self.encoding {
            [
                Encoding::Auto,
                Encoding::Utf8,
                Encoding::Utf16Le,
                Encoding::Utf16Be,
                Encoding::Windows1252,
                Encoding::Windows1254,
            ]
            .map(|e| {
                let item = MenuItem::new(encoding_name(e, t.automatic));
                (
                    item.checked(e == self.request.encoding),
                    Action::Encoding(e),
                )
            })
            .into()
        } else if id == self.limit {
            [0, 1 << 20, 10 << 20, 100 << 20, 1 << 30]
                .map(|n| {
                    let name = if n == 0 {
                        t.unlimited.into()
                    } else {
                        look::size(n, t.lang)
                    };
                    let item = MenuItem::new(name).checked(n == self.request.max_file_size);
                    (item, Action::LargestFile(n))
                })
                .into()
        } else {
            if id == self.go {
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
            } else if let Some(TableEvent::Row(row)) = self.table.event(id) {
                self.table.select(Some(row));
                let double = self.clicks.click(row);
                match Self::at(&self.starts, row) {
                    (file, None) if !double => self.fold(file),
                    _ if double => self.open(cx, false),
                    _ => {}
                }
                self.show(cx, area);
            }
            return;
        };
        let at = below(cx.ui, id);
        cx.out.push(Action::Menu(menu, at, 250.));
    }
    /// Show or hide the lines of one file.
    fn fold(&mut self, file: usize) {
        if !self.closed.remove(&file) {
            self.closed.insert(file);
        }
        self.starts.truncate(file + 1);
        self.rows();
    }
    fn selected(&self) -> Option<PathBuf> {
        let (file, _) = Self::at(&self.starts, self.table.selected()?);
        Some(lock(&self.found).files[file].path.clone())
    }
    pub fn open(&mut self, cx: &mut Cx, reveal: bool) {
        if let Some(path) = self.selected() {
            cx.out.push(if reveal {
                Action::Reveal(path)
            } else {
                Action::Open(path)
            });
        }
    }
    pub fn copy(&mut self, cx: &mut Cx) -> bool {
        let Some(path) = self.selected() else {
            return false;
        };
        cx.out
            .push(Action::Copy(path.to_string_lossy().into_owned()));
        true
    }
    pub fn context(&mut self, cx: &mut Cx, id: Option<Id>, at: (f32, f32), area: Rect) {
        if let Some(id) = id {
            let Some(TableEvent::Row(row)) = self.table.event(id) else {
                return;
            };
            self.table.select(Some(row));
            self.show(cx, area);
        }
        let Some(path) = self.selected() else { return };
        let mut items = entry_menu(cx, path, false);
        let row = self.table.selected().unwrap();
        if let (file, Some(line)) = Self::at(&self.starts, row) {
            let text = lock(&self.found).files[file].lines[line].text.to_string();
            items.push((MenuItem::new(cx.t.copy_line), Action::Copy(text)));
        }
        cx.out.push(Action::Menu(items, at, 300.));
    }
    /// The page has another text field besides the main one.
    pub fn is_field(&self, id: Id) -> bool {
        [self.input, self.extensions, self.excludes].contains(&id)
    }
}
fn encoding_name(e: Encoding, automatic: &'static str) -> &'static str {
    match e {
        Encoding::Auto => automatic,
        Encoding::Utf8 => "UTF-8",
        Encoding::Utf16Le => "UTF-16 LE",
        Encoding::Utf16Be => "UTF-16 BE",
        Encoding::Windows1252 => "Windows-1252",
        Encoding::Windows1254 => "Windows-1254",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rows_map_to_files_and_lines() {
        // Two lines, a closed file, one line.
        let starts = [0, 3, 4, 6];
        let all: Vec<_> = (0..6).map(|r| Content::at(&starts, r)).collect();
        assert_eq!(
            all,
            [
                (0, None),
                (0, Some(0)),
                (0, Some(1)),
                (1, None),
                (2, None),
                (2, Some(0))
            ]
        );
    }
}
