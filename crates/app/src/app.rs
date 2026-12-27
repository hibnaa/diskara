//! Window: navigation, status bar, menus and actions.
use crate::{
    content::Content,
    disk::Disk,
    files::Files,
    lang::{Lang, Texts},
    look::{self, button, count, label, size},
    page::{Action, Cx, Page, PickFor},
    prefs::{Prefs, enabled, status_text},
    settings::Settings,
    shared::{Command, Core, Task, lock},
};
use diskara_engine::{catalog::Status, scan::Exclusions};
use diskara_platform::{Usage, Volume};
use nativyra::*;
use std::{
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering::Relaxed},
    },
    thread::Thread,
    time::{Duration, Instant},
};

const NAV: f32 = 172.;
const STATUS: f32 = 30.;
/// Tick while something is running, and otherwise.
const FAST: Duration = Duration::from_millis(250);
const SLOW: Duration = Duration::from_secs(3);

pub struct App {
    set: Settings,
    core: Arc<Core>,
    t: &'static Texts,
    system: SystemPreferences,
    out: Vec<Action>,
    nav: Id,
    tabs: [Id; 4],
    gauges: Id,
    bar: Id,
    status: Id,
    pause: Id,
    page: Page,
    files: Files,
    content: Content,
    disk: Disk,
    prefs: Prefs,
    menu: Menu,
    actions: Vec<Action>,
    bounds: Rect,
    volumes: Option<Task<Vec<Volume>>>,
    listed: Instant,
    pick: Option<(Task<Option<PathBuf>>, PickFor)>,
    /// Message with the time it appeared.
    notice: Option<(String, Instant)>,
    usage: (Usage, Instant),
    busy: Arc<AtomicBool>,
    ticker: Option<Thread>,
    /// Place from the command line, applied when volumes are known.
    start: Option<(Page, PathBuf)>,
}
/// Context for a page from the remaining fields.
macro_rules! cx {
    ($s:ident, $ui:expr) => {
        &mut Cx {
            ui: $ui,
            set: &mut $s.set,
            core: &$s.core,
            t: $s.t,
            out: &mut $s.out,
        }
    };
}
fn texts(set: &Settings) -> &'static Texts {
    set.lang
        .unwrap_or(if diskara_platform::prefers_turkish() {
            Lang::Turkish
        } else {
            Lang::English
        })
        .texts()
}

impl App {
    pub fn new(
        ui: &mut Ui,
        mut set: Settings,
        directory: PathBuf,
        start: Option<(Page, PathBuf)>,
    ) -> Self {
        let t = texts(&set);
        ui.theme = look::theme(set.look, &SystemPreferences::default());
        let nav = ui.panel(Rect::default(), Paint(Ink::Surface, 255), 0.);
        let core = Core::new(directory, set.limits, nav);
        let tabs = Page::ALL.map(|_| {
            let id = button(ui, nav, "");
            ui.set_style(id, Style::Flat);
            id
        });
        let gauges = label(ui, nav, "");
        let mut out = Vec::new();
        let cx = &mut Cx {
            ui,
            set: &mut set,
            core: &core,
            t,
            out: &mut out,
        };
        let files = Files::new(cx);
        let content = Content::new(cx);
        let disk = Disk::new(cx);
        let prefs = Prefs::new(cx);
        let bar = ui.panel(Rect::default(), Paint(Ink::Surface, 255), 0.);
        let status = label(ui, bar, "");
        ui.set_font(status, 12., Align::Start, true);
        let pause = button(ui, bar, "");
        ui.set_font(pause, 12., Align::Center, true);
        ui.input(Input::Focus(files.input));
        let mut app = Self {
            set,
            core,
            t,
            system: SystemPreferences::default(),
            out,
            nav,
            tabs,
            gauges,
            bar,
            status,
            pause,
            page: Page::Files,
            files,
            content,
            disk,
            prefs,
            menu: Menu::default(),
            actions: Vec::new(),
            bounds: Rect::default(),
            volumes: None,
            listed: Instant::now(),
            pick: None,
            notice: None,
            usage: (diskara_platform::usage(), Instant::now()),
            busy: Arc::new(AtomicBool::new(true)),
            ticker: None,
            start,
        };
        app.relabel(ui);
        app
    }
    fn relabel(&mut self, ui: &mut Ui) {
        let t = self.t;
        let names = [t.page_files, t.page_content, t.page_disk, t.page_settings];
        for (i, (id, name)) in self.tabs.iter().zip(names).enumerate() {
            ui.set_text(*id, name);
            let selected = Page::ALL[i] == self.page;
            ui.set_kind(*id, Kind::Tab { selected });
            let paint = if selected { Paint::TEXT } else { Paint::MUTED };
            let mut p = vec![
                Piece::text(Rect::new(16., 0., 118., 34.), name, 14., paint),
                Piece::text(
                    Rect::new(110., 0., 36., 34.),
                    format!("{}", i + 1),
                    11.,
                    Paint::MUTED,
                )
                .aligned(Align::End),
            ];
            if selected {
                p.push(Piece::fill(Rect::new(4., 9., 3., 16.), 1.5, Paint::ACCENT));
            }
            ui.set_pieces(*id, p);
        }
    }
    fn body(&self) -> Rect {
        let b = self.bounds;
        Rect::new(NAV, 0., (b.w - NAV).max(0.), (b.h - STATUS).max(0.))
    }
    fn arrange(&mut self, ui: &mut Ui) {
        let b = self.bounds;
        if !b.valid() {
            return;
        }
        ui.set_bounds(self.nav, Rect::new(0., 0., NAV, b.h));
        for (i, id) in self.tabs.iter().enumerate() {
            ui.set_bounds(*id, Rect::new(8., 14. + i as f32 * 38., NAV - 16., 34.));
        }
        ui.set_bounds(self.gauges, Rect::new(16., b.h - 92., NAV - 32., 80.));
        ui.set_bounds(self.bar, Rect::new(NAV, b.h - STATUS, b.w - NAV, STATUS));
        ui.set_bounds(
            self.pause,
            Rect::new(b.w - 110., b.h - STATUS + 4., 100., 22.),
        );
        ui.set_bounds(
            self.status,
            Rect::new(NAV + 14., b.h - STATUS, (b.w - NAV - 136.).max(0.), STATUS),
        );
        let body = self.body();
        let on = |p| {
            if self.page == p {
                body
            } else {
                Rect::default()
            }
        };
        let (f, c, d, s) = (
            on(Page::Files),
            on(Page::Content),
            on(Page::Disk),
            on(Page::Settings),
        );
        let cx = cx!(self, ui);
        self.files.layout(cx, f);
        self.content.layout(cx, c);
        self.disk.layout(cx, d);
        self.prefs.layout(cx, s);
    }
    fn go(&mut self, ui: &mut Ui, page: Page) {
        self.page = page;
        self.relabel(ui);
        self.arrange(ui);
        let id = match page {
            Page::Files => self.files.input,
            Page::Content => self.content.input,
            Page::Disk => self.disk.focus_target(),
            Page::Settings => self.tabs[3],
        };
        ui.input(Input::Focus(id));
        if page == Page::Settings {
            self.list_volumes();
        }
    }
    fn list_volumes(&mut self) {
        if self.volumes.is_none() {
            self.volumes = Some(Task::start(&self.core.wake, |_| {
                diskara_platform::volumes()
            }));
        }
    }
    fn follow(&mut self, ui: &mut Ui, restart: bool) {
        let cx = cx!(self, ui);
        let volumes = self.prefs.volumes.iter();
        let volumes = volumes.filter(|v| enabled(cx, v)).cloned().collect();
        self.core.send(Command::Follow {
            volumes,
            exclusions: Exclusions::new(&self.set.exclusions),
            restart,
        });
    }
    fn save(&mut self) {
        if let Err(e) = self.set.save(&self.core.directory) {
            self.core.notify(e.to_string());
        }
    }
    /// Run requests of the pages until none are left.
    fn act(&mut self, ui: &mut Ui) {
        while !self.out.is_empty() {
            for action in std::mem::take(&mut self.out) {
                self.perform(ui, action);
            }
        }
        self.update(ui);
    }
    fn perform(&mut self, ui: &mut Ui, action: Action) {
        match action {
            Action::Menu(items, at, width) => {
                let (items, actions): (Vec<_>, Vec<_>) = items.into_iter().unzip();
                self.actions = actions;
                self.menu.open(ui, &items, at, width, self.bounds);
            }
            Action::Open(path) => self.shell(path, diskara_platform::open),
            Action::Reveal(path) => self.shell(path, diskara_platform::reveal),
            Action::Copy(text) => {
                ui.copy(text);
                self.core.notify(self.t.copied);
            }
            Action::Place(page, place) => {
                if self.page != page {
                    self.go(ui, page);
                }
                let cx = cx!(self, ui);
                match page {
                    Page::Files => self.files.set_place(cx, place),
                    Page::Content => self.content.set_place(cx, place),
                    Page::Disk => self.disk.set_place(cx, place),
                    Page::Settings => {}
                }
                self.arrange(ui);
            }
            Action::Pick(purpose) => {
                if self.pick.is_none() {
                    let title = self.t.choose_folder;
                    let task = Task::start(&self.core.wake, move |_| {
                        diskara_platform::pick_folder(title)
                    });
                    self.pick = Some((task, purpose));
                }
            }
            Action::Filter(key, value) => self.files.set_filter(cx!(self, ui), key, value),
            Action::Kinds(kinds) => {
                self.files.set_kinds(cx!(self, ui), kinds);
                self.arrange(ui);
            }
            Action::Query(text) => self.files.set_query(cx!(self, ui), &text),
            Action::ClearHistory => {
                self.set.history.clear();
                self.save();
                self.rebuild(ui);
            }
            Action::Encoding(e) => {
                self.content.set_encoding(cx!(self, ui), e);
                self.arrange(ui);
            }
            Action::LargestFile(n) => {
                self.content.set_limit(cx!(self, ui), n);
                self.arrange(ui);
            }
            Action::Look(look) => {
                self.set.look = look;
                ui.theme = look::theme(look, &self.system);
                self.out.push(Action::Save);
            }
            Action::Language(lang) => {
                self.set.lang = lang;
                self.t = texts(&self.set);
                self.relabel(ui);
                let cx = cx!(self, ui);
                self.files.relabel(cx);
                self.content.relabel(cx);
                self.disk.relabel(cx);
                self.arrange(ui);
                self.out.push(Action::Save);
            }
            Action::Gpu(on) => {
                self.set.gpu = on;
                self.out.push(Action::Save);
            }
            Action::Cpu(v) => {
                self.set.limits.cpu_percent = v;
                self.out.push(Action::Save);
            }
            Action::Memory(v) => {
                self.set.limits.memory = v;
                self.out.push(Action::Save);
            }
            Action::Io(v) => {
                self.set.limits.io_per_second = v;
                self.out.push(Action::Save);
            }
            Action::Exclude(rule) => {
                if !self.set.exclusions.contains(&rule) {
                    self.set.exclusions.push(rule);
                    self.follow(ui, true);
                    self.out.push(Action::Save);
                }
            }
            Action::Include(rule) => {
                self.set.exclusions.retain(|r| *r != rule);
                self.follow(ui, true);
                self.out.push(Action::Save);
            }
            Action::Volume(key, on) => {
                self.set.volumes.insert(key, on);
                self.follow(ui, false);
                self.out.push(Action::Save);
            }
            Action::Rescan(key) => self.each(&key, |s| s.request_rescan()),
            Action::FastScan(key) => self.each(&key, |s| s.request_elevated_scan()),
            Action::DeleteIndex => {
                self.core.send(Command::Clear);
                self.follow(ui, true);
            }
            Action::Save => {
                self.core.governor.set_limits(self.set.limits);
                self.save();
                self.rebuild(ui);
            }
            Action::Notice(text) => self.notice = Some((text, Instant::now())),
        }
    }
    fn rebuild(&mut self, ui: &mut Ui) {
        if self.page == Page::Settings {
            self.prefs.build(cx!(self, ui));
        }
    }
    fn each(&self, key: &str, f: impl Fn(&diskara_engine::catalog::Store)) {
        for store in self.core.catalog.stores() {
            if store.volume.key == key {
                f(&store);
            }
        }
    }
    /// The shell may take seconds to answer.
    fn shell(&self, path: PathBuf, f: fn(&Path) -> std::io::Result<()>) {
        let (core, failed) = (self.core.clone(), self.t.open_failed);
        let _ = std::thread::Builder::new().spawn(move || {
            if let Err(e) = f(&path) {
                core.notify(format!("{failed}: {} ({e})", path.display()));
            }
        });
    }
    fn picked(&mut self, ui: &mut Ui, folder: PathBuf, purpose: PickFor) {
        match purpose {
            PickFor::Place(page) => self.out.push(Action::Place(page, Some(folder))),
            PickFor::Exclusion => {
                let text = folder.to_string_lossy().into_owned();
                self.out.push(Action::Exclude(text));
            }
            PickFor::Export { format, files } => {
                self.disk.export(cx!(self, ui), folder, format, files)
            }
        }
    }
    /// Refresh status bar and gauges. Returns true when something changed.
    fn update(&mut self, ui: &mut Ui) -> bool {
        let t = self.t;
        if let Some(text) = lock(&self.core.notice).take() {
            self.notice = Some((text, Instant::now()));
        }
        if self
            .notice
            .as_ref()
            .is_some_and(|n| n.1.elapsed() > Duration::from_secs(6))
        {
            self.notice = None;
        }
        let stores = self.core.catalog.stores();
        let scanning: Vec<_> = stores
            .iter()
            .filter(|s| matches!(s.status(), Status::Scanning | Status::Rescanning))
            .collect();
        let paused = scanning.iter().any(|s| s.progress().paused());
        let line = if let Some((text, _)) = &self.notice {
            text.clone()
        } else if stores.is_empty() {
            t.no_index.into()
        } else {
            let cx = cx!(self, ui);
            let parts: Vec<String> = stores
                .iter()
                .map(|s| {
                    let root = s.volume.root.to_string_lossy();
                    let status = s.status();
                    let entries = match status {
                        Status::Rescanning => s.progress().done(),
                        _ => s.try_index().map_or(0, |x| x.len() as u64),
                    };
                    let root = if root.len() > 1 {
                        root.trim_end_matches('\\')
                    } else {
                        &root
                    };
                    let state = if paused && scanning.iter().any(|p| Arc::ptr_eq(p, s)) {
                        t.pause
                    } else {
                        status_text(cx, &status)
                    };
                    format!("{root} {} {} · {state}", count(entries, t.lang), t.entries)
                })
                .collect();
            parts.join("    ")
        };
        let mut changed = ui.set_text(self.status, &line);
        changed |= ui.set_text(self.pause, if paused { t.resume } else { t.pause });
        let area = Rect::new(self.bounds.w - 110., self.bounds.h - STATUS + 4., 100., 22.);
        let shown = !scanning.is_empty();
        ui.set_bounds(self.pause, if shown { area } else { Rect::default() });

        // Averages over at least half a second are steady enough to read.
        let elapsed = self.usage.1.elapsed();
        if elapsed > Duration::from_millis(500) {
            let now = diskara_platform::usage();
            let old = std::mem::replace(&mut self.usage, (now, Instant::now())).0;
            let threads = std::thread::available_parallelism().map_or(1, |n| n.get());
            let seconds = elapsed.as_secs_f64();
            let cpu = now.cpu.saturating_sub(old.cpu).as_secs_f64() / seconds / threads as f64;
            let moved = (now.read + now.written).saturating_sub(old.read + old.written);
            let io = (moved as f64 / seconds) as u64;
            // Small changes are not worth a redraw.
            let io = if io < 100 << 10 { 0 } else { io };
            let limit = self.set.limits.memory;
            changed |= self.draw_gauges(ui, cpu.min(1.), now.resident, limit, io);
        }
        let busy = shown && !paused
            || stores.iter().any(|s| s.status() == Status::Loading)
            || self.files.busy()
            || self.content.busy()
            || self.disk.busy()
            || self.pick.is_some()
            || self.volumes.is_some()
            || self.notice.is_some();
        if busy
            && !self.busy.swap(busy, Relaxed)
            && let Some(t) = &self.ticker
        {
            t.unpark();
        }
        self.busy.store(busy, Relaxed);
        changed
    }
    fn draw_gauges(&self, ui: &mut Ui, cpu: f64, memory: u64, limit: u64, io: u64) -> bool {
        let t = self.t;
        let lines = [
            ("CPU", look::whole((cpu * 100.).round() as u32, t.lang), cpu),
            (t.memory, size(memory, t.lang), memory as f64 / limit as f64),
            (t.disk, format!("{}/s", size(io, t.lang)), io as f64 / 1e9),
        ];
        let text = lines.each_ref().map(|l| format!("{} {}", l.0, l.1));
        if !ui.set_text(self.gauges, &text.join(", ")) {
            return false;
        }
        let w = NAV - 32.;
        let mut p = Vec::new();
        for (i, (name, value, part)) in lines.into_iter().enumerate() {
            let y = i as f32 * 26.;
            let r = Rect::new(0., y, w, 16.);
            p.push(Piece::text(r, name, 11., Paint::MUTED));
            p.push(Piece::text(r, value, 11., Paint::TEXT).aligned(Align::End));
            let done = w * part.clamp(0., 1.) as f32;
            let track = Paint(Ink::Secondary, 255);
            p.push(Piece::fill(Rect::new(0., y + 18., w, 3.), 1.5, track));
            p.push(Piece::fill(
                Rect::new(0., y + 18., done, 3.),
                1.5,
                Paint::ACCENT,
            ));
        }
        ui.set_pieces(self.gauges, p)
    }
    fn close_menu(&mut self, ui: &mut Ui) -> bool {
        self.actions.clear();
        self.menu.close(ui)
    }
    fn table(&mut self) -> Option<&mut Table> {
        match self.page {
            Page::Files => Some(&mut self.files.table),
            Page::Content => Some(&mut self.content.table),
            Page::Disk => Some(&mut self.disk.table),
            Page::Settings => None,
        }
    }
    fn draw(&mut self, ui: &mut Ui) {
        let cx = cx!(self, ui);
        match self.page {
            Page::Files => self.files.draw(cx),
            Page::Content => self.content.draw(cx),
            Page::Disk => self.disk.draw(cx),
            Page::Settings => {}
        }
    }
    fn step(&mut self, ui: &mut Ui, step: Step) -> bool {
        if self.page == Page::Settings {
            let page = f64::from(self.body().h) * 0.8;
            let pixels = match step {
                Step::Up => -40.,
                Step::Down => 40.,
                Step::PageUp => -page,
                Step::PageDown => page,
                Step::First => f64::NEG_INFINITY,
                Step::Last => f64::INFINITY,
            };
            return self.prefs.scroll(cx!(self, ui), pixels);
        }
        if !self.table().is_some_and(|t| t.step(step)) {
            return false;
        }
        if self.page == Page::Content {
            let body = self.body();
            self.content.show(cx!(self, ui), body);
        } else {
            self.draw(ui);
        }
        true
    }
    fn enter(&mut self, ui: &mut Ui, reveal: bool) -> bool {
        let focus = ui.focused();
        let field = ui.editing().is_some();
        // A focused button keeps its own meaning.
        if focus.is_some() && !field {
            return false;
        }
        let cx = cx!(self, ui);
        match self.page {
            Page::Files => self.files.open(cx, reveal),
            Page::Content if focus.is_some_and(|id| self.content.is_field(id)) => {
                self.content.run(cx)
            }
            Page::Content => self.content.open(cx, reveal),
            Page::Disk if focus.is_some_and(|id| self.disk.is_field(id)) => self.disk.run(cx),
            Page::Disk => self.disk.open(cx, reveal),
            Page::Settings => {
                if !focus.is_some_and(|id| self.prefs.is_rule(id)) || !self.prefs.add_rule(cx) {
                    return false;
                }
            }
        }
        true
    }
    fn handle(&mut self, ui: &mut Ui, key: &Key, m: Modifiers) -> bool {
        if self.menu.is_open() {
            return match key {
                Key::Named(NamedKey::Escape) => self.close_menu(ui),
                Key::Named(NamedKey::ArrowDown) => {
                    self.menu.step(ui, false);
                    true
                }
                Key::Named(NamedKey::ArrowUp) => {
                    self.menu.step(ui, true);
                    true
                }
                _ => false,
            };
        }
        let editing = ui.editing().is_some();
        match key {
            Key::Character(c) if m.command && !m.alt => match c.to_lowercase().as_str() {
                n @ ("1" | "2" | "3" | "4") => {
                    self.go(ui, Page::ALL[n.parse::<usize>().unwrap() - 1]);
                    true
                }
                "f" => {
                    self.go(ui, self.page);
                    ui.edit(Edit::SelectAll, false);
                    true
                }
                "o" if self.page != Page::Settings => {
                    self.out.push(Action::Pick(PickFor::Place(self.page)));
                    true
                }
                "c" => {
                    let cx = cx!(self, ui);
                    match self.page {
                        Page::Files => self.files.copy(cx),
                        Page::Content => self.content.copy(cx),
                        Page::Disk => self.disk.copy(cx),
                        Page::Settings => false,
                    }
                }
                _ => false,
            },
            Key::Named(named) => match named {
                NamedKey::Enter => self.enter(ui, m.command),
                NamedKey::F5 => {
                    let cx = cx!(self, ui);
                    match self.page {
                        Page::Files => self.files.run(cx),
                        Page::Content => self.content.run(cx),
                        Page::Disk => self.disk.run(cx),
                        Page::Settings => self.list_volumes(),
                    }
                    true
                }
                NamedKey::Escape => {
                    let cx = cx!(self, ui);
                    match self.page {
                        Page::Files => {
                            self.files.set_query(cx, "");
                            true
                        }
                        Page::Content => self.content.cancel(cx),
                        Page::Disk => self.disk.cancel(cx) || self.disk.go_up(cx),
                        Page::Settings => false,
                    }
                }
                NamedKey::ArrowUp => self.step(ui, Step::Up),
                NamedKey::ArrowDown => self.step(ui, Step::Down),
                NamedKey::PageUp => self.step(ui, Step::PageUp),
                NamedKey::PageDown => self.step(ui, Step::PageDown),
                NamedKey::Home if !editing || m.command => self.step(ui, Step::First),
                NamedKey::End if !editing || m.command => self.step(ui, Step::Last),
                NamedKey::ArrowLeft | NamedKey::ArrowRight
                    if !editing && self.page == Page::Disk =>
                {
                    let open = *named == NamedKey::ArrowRight;
                    self.disk.fold(cx!(self, ui), open)
                }
                NamedKey::Backspace if !editing && self.page == Page::Disk => {
                    self.disk.go_up(cx!(self, ui))
                }
                NamedKey::ContextMenu => self.menu_here(ui, None),
                NamedKey::F10 if m.shift => self.menu_here(ui, None),
                _ => false,
            },
            _ => false,
        }
    }
    fn menu_here(&mut self, ui: &mut Ui, id: Option<Id>) -> bool {
        let body = self.body();
        let at = match id {
            Some(_) => ui.pointer().unwrap_or((body.x, body.y)),
            None => (body.x + 60., body.y + 160.),
        };
        let cx = cx!(self, ui);
        match self.page {
            Page::Files => self.files.context(cx, id, at),
            Page::Content => self.content.context(cx, id, at, body),
            Page::Disk => self.disk.context(cx, id, at),
            Page::Settings => return false,
        }
        true
    }
}

impl Application for App {
    fn connected(&mut self, dispatcher: Dispatcher) -> std::io::Result<()> {
        self.core.wake.connect(dispatcher);
        self.list_volumes();
        let (busy, wake) = (self.busy.clone(), self.core.wake.clone());
        let ticker = std::thread::Builder::new()
            .name("ticker".into())
            .spawn(move || {
                loop {
                    let wait = if busy.load(Relaxed) { FAST } else { SLOW };
                    std::thread::park_timeout(wait);
                    wake.call();
                }
            })?;
        self.ticker = Some(ticker.thread().clone());
        Ok(())
    }
    fn wake(&mut self, ui: &mut Ui, _: Id) -> bool {
        self.core.wake.received();
        self.core.tidy();
        let mut changed = false;
        if let Some(v) = self.volumes.take_if(|v| !v.running()) {
            self.listed = Instant::now();
            let new = v.take().unwrap_or_default();
            let keys = |v: &[Volume]| -> Vec<(String, PathBuf)> {
                v.iter().map(|v| (v.key.clone(), v.root.clone())).collect()
            };
            if keys(&new) != keys(&self.prefs.volumes) {
                // Entries of a removed disk stay searchable as offline.
                for old in std::mem::take(&mut self.prefs.volumes) {
                    if !new.iter().any(|v| v.key == old.key) {
                        let stores = self.core.catalog.stores();
                        if stores.iter().any(|s| s.volume.key == old.key) {
                            self.prefs.volumes.push(old);
                        }
                    }
                }
                self.prefs.volumes.extend(new);
                self.prefs.volumes.sort_by(|a, b| a.root.cmp(&b.root));
                self.follow(ui, false);
                self.rebuild(ui);
                changed = true;
            }
            if let Some((page, place)) = self.start.take() {
                self.out.push(Action::Place(page, Some(place)));
            }
        } else if self.listed.elapsed() > Duration::from_secs(20) {
            self.list_volumes();
        }
        if let Some((task, purpose)) = self.pick.take_if(|p| !p.0.running())
            && let Some(folder) = task.take().flatten()
        {
            self.picked(ui, folder, purpose);
        }
        let page = self.page;
        let cx = cx!(self, ui);
        changed |= self.files.poll(cx, page == Page::Files);
        changed |= self.content.poll(cx, page == Page::Content);
        changed |= self.disk.poll(cx, page == Page::Disk);
        if page == Page::Settings {
            changed |= self.prefs.poll(cx);
        }
        if !self.out.is_empty() {
            self.act(ui);
            changed = true;
        }
        self.update(ui) || changed
    }
    fn edited(&mut self, ui: &mut Ui, id: Id) {
        if id == self.files.input {
            self.files.edited(cx!(self, ui));
            self.act(ui);
        }
    }
    fn layout(&mut self, ui: &mut Ui, bounds: Rect) {
        self.close_menu(ui);
        self.bounds = bounds;
        if bounds.w >= 760. && bounds.h >= 480. {
            self.set.size = (bounds.w as u32, bounds.h as u32);
        }
        self.arrange(ui);
        self.update(ui);
    }
    fn activate(&mut self, ui: &mut Ui, id: Id) {
        if let Some(i) = self.menu.index(id) {
            let action = self.actions.get(i).cloned();
            self.close_menu(ui);
            self.out.extend(action);
        } else if let Some(i) = self.tabs.iter().position(|&t| t == id) {
            self.go(ui, Page::ALL[i]);
        } else if id == self.pause {
            for store in self.core.catalog.stores() {
                let job = store.progress();
                if job.paused() {
                    job.resume();
                } else if matches!(store.status(), Status::Scanning | Status::Rescanning) {
                    job.pause();
                }
            }
        } else {
            let body = self.body();
            let cx = cx!(self, ui);
            match self.page {
                Page::Files => self.files.activate(cx, id),
                Page::Content => self.content.activate(cx, id, body),
                Page::Disk => self.disk.activate(cx, id, body),
                Page::Settings => self.prefs.activate(cx, id),
            }
        }
        self.act(ui);
    }
    fn shortcut(&mut self, _: &mut Ui, _: &Key) -> bool {
        false
    }
    fn key(&mut self, ui: &mut Ui, key: &Key, modifiers: Modifiers) -> bool {
        let used = self.handle(ui, key, modifiers);
        if used {
            self.act(ui);
        }
        used
    }
    fn context(&mut self, ui: &mut Ui, id: Id) -> bool {
        self.menu_here(ui, Some(id));
        self.act(ui);
        true
    }
    fn dismiss(&mut self, ui: &mut Ui) -> bool {
        self.close_menu(ui)
    }
    fn scroll(&mut self, ui: &mut Ui, pixels: f64) -> bool {
        if self.menu.is_open() {
            return false;
        }
        if self.page == Page::Settings {
            return self.prefs.scroll(cx!(self, ui), pixels);
        }
        let moved = self.table().is_some_and(|t| t.scroll(pixels));
        if moved {
            self.draw(ui);
        }
        moved
    }
    fn hover(&mut self, ui: &mut Ui, x: f32, y: f32) -> bool {
        self.page == Page::Disk && self.disk.hover(cx!(self, ui), x, y)
    }
    fn scroll_horizontal(&mut self, ui: &mut Ui, pixels: f64) -> bool {
        let moved =
            !self.menu.is_open() && self.table().is_some_and(|t| t.scroll_sideways(ui, pixels));
        if moved {
            self.draw(ui);
        }
        moved
    }
    /// Pages handle rows and headers themselves in `activate`. What is left
    /// for the table is a double click between two headers, which fits the
    /// column to its content.
    fn control(&mut self, ui: &mut Ui, event: ControlEvent) {
        let Some(table) = self.table() else { return };
        let own = match event {
            ControlEvent::Activated(id) => table.event(id).is_none(),
            ControlEvent::Measured { .. } => true,
            _ => false,
        };
        if own && table.control(ui, &event) {
            self.draw(ui);
        }
    }
    fn drag(&mut self, ui: &mut Ui, id: Id, x: f32, y: f32) -> bool {
        let moved = self.table().is_some_and(|t| t.drag_to(ui, id, x, y));
        if moved {
            self.draw(ui);
        }
        moved
    }
    fn drag_end(&mut self, _: &mut Ui) {
        if let Some(t) = self.table() {
            t.release();
        }
    }
    fn dropped(&mut self, ui: &mut Ui, path: &Path) -> bool {
        // A file stands for the folder that contains it.
        let folder = if path.is_dir() {
            Some(path)
        } else {
            path.parent()
        };
        let Some(folder) = folder else { return false };
        let folder = folder.to_owned();
        self.close_menu(ui);
        self.out.push(match self.page {
            Page::Settings => Action::Exclude(folder.to_string_lossy().into_owned()),
            page => Action::Place(page, Some(folder)),
        });
        self.act(ui);
        true
    }
    fn event(&mut self, ui: &mut Ui, event: Event) -> bool {
        match event {
            Event::Preferences(system) => {
                self.system = system;
                ui.theme = look::theme(self.set.look, &system);
                self.draw(ui);
                true
            }
            // Replaces the message that the path was copied.
            Event::ClipboardFailed(e) => {
                let text = format!("{}: {}", self.t.clipboard_failed, e.message);
                self.core.notify(text);
                false
            }
            _ => false,
        }
    }
    /// Windows ends the session or a callback panicked. Nothing else runs
    /// afterwards that could save the index.
    fn save_state(&mut self) {
        self.save();
        self.core.stop();
    }
}
impl Drop for App {
    fn drop(&mut self) {
        self.save_state();
    }
}
