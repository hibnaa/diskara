//! Settings page. Rebuilt from the settings after every change.
use crate::{
    lang::Lang,
    look::{button, count, field, label, size, toggle, whole, width},
    page::{Action, Cx, PickFor, below, volume_name},
    settings::Look,
};
use diskara_engine::catalog::Status;
use diskara_platform::{Kind as Drive, Volume};
use nativyra::*;

#[derive(Clone, Copy)]
enum Choice {
    Look,
    Language,
    Renderer,
    Cpu,
    Memory,
    Io,
}
#[derive(Clone)]
enum Effect {
    Do(Action),
    Choose(Choice),
    AddRule,
    Battery,
    History,
}
pub struct Prefs {
    pub page: Id,
    content: Option<Id>,
    controls: Vec<(Id, Effect)>,
    rule: Option<Id>,
    offset: f32,
    height: f32,
    area: Rect,
    /// Volumes that are present, indexed or not.
    pub volumes: Vec<Volume>,
    /// Description of what the page shows, to skip needless rebuilds.
    shown: String,
}
const ROW: f32 = 36.;

pub fn enabled(cx: &Cx, v: &Volume) -> bool {
    let set = &cx.set.volumes;
    // `volume.default` in the settings file applies to unknown disks.
    let default = v.kind == Drive::Fixed && *set.get("default").unwrap_or(&true);
    *set.get(&v.key).unwrap_or(&default)
}
pub fn status_text(cx: &Cx, status: &Status) -> &'static str {
    let t = cx.t;
    match status {
        Status::Loading => t.loading,
        Status::Scanning => t.scanning,
        Status::Rescanning => t.rescanning,
        Status::Live => t.live,
        Status::Static => t.static_,
        Status::Offline => t.offline,
        Status::Full => t.full,
    }
}

impl Prefs {
    pub fn new(cx: &mut Cx) -> Self {
        Self {
            page: cx.ui.group(Rect::default()),
            content: None,
            controls: Vec::new(),
            rule: None,
            offset: 0.,
            height: 0.,
            area: Rect::default(),
            volumes: Vec::new(),
            shown: String::new(),
        }
    }
    pub fn layout(&mut self, cx: &mut Cx, area: Rect) {
        cx.ui.set_bounds(self.page, area);
        self.area = area;
        if area.valid() {
            self.build(cx);
        } else if let Some(old) = self.content.take() {
            cx.ui.remove(old);
            self.controls.clear();
            self.rule = None;
        }
    }
    fn state(&self, cx: &Cx) -> String {
        let mut s = String::new();
        for store in cx.core.catalog.stores() {
            let entries = store.try_index().map_or(0, |x| x.len());
            let live = store.status() == Status::Live;
            // Live volumes change all the time by a few entries.
            let entries = if live {
                entries / 1000
            } else {
                entries / 50_000
            };
            s += &format!("{} {:?} {entries};", store.volume.key, store.status());
        }
        s
    }
    pub fn poll(&mut self, cx: &mut Cx) -> bool {
        // A rebuild would interrupt typing and menus.
        if self.content.is_none()
            || self.state(cx) == self.shown
            || cx.ui.editing().is_some()
            || cx.ui.modal().is_some()
            || cx.ui.pressed().is_some()
        {
            return false;
        }
        self.build(cx);
        true
    }
    pub fn build(&mut self, cx: &mut Cx) {
        let t = cx.t;
        let focus = cx.ui.focused();
        let focus = self.controls.iter().position(|c| Some(c.0) == focus);
        let typed = self.rule.and_then(|id| cx.ui.text(id).map(str::to_owned));
        if let Some(old) = self.content.take() {
            cx.ui.remove(old);
        }
        self.controls.clear();
        self.shown = self.state(cx);
        let a = self.area.inset(14.);
        let group = cx.ui.group(a);
        cx.ui.set_parent(group, Some(self.page));
        self.content = Some(group);
        let wide = a.w.min(860.);
        let mut y = a.y - self.offset;
        let set = cx.set.clone();

        let heading = |ui: &mut Ui, y: &mut f32, text: &str| {
            let id = label(ui, group, text);
            ui.set_font(id, 17., Align::Start, true);
            ui.set_kind(id, Kind::Heading);
            ui.set_bounds(id, Rect::new(a.x, *y + 6., wide, 26.));
            *y += 40.;
        };
        let text = |ui: &mut Ui, y: f32, w: f32, text: &str| {
            let id = label(ui, group, text);
            ui.set_bounds(id, Rect::new(a.x, y, w, 30.));
        };
        let controls = &mut self.controls;
        // One label with buttons from the right edge.
        let mut row = |ui: &mut Ui, y: &mut f32, name: &str, items: Vec<(String, Effect)>| {
            let mut right = a.x + wide;
            let mut ids = Vec::new();
            for (caption, effect) in items.into_iter().rev() {
                let w = width(&caption);
                right -= w;
                let id = button(ui, group, &caption);
                if !name.is_empty() {
                    ui.set_name(id, format!("{name}: {caption}"));
                }
                ui.set_bounds(id, Rect::new(right, *y, w, 30.));
                right -= 8.;
                ids.push(id);
                controls.push((id, effect));
            }
            text(ui, *y, (right - a.x).max(0.), name);
            *y += ROW;
            ids
        };
        let choice = |current: String| format!("{current} ▾");

        heading(cx.ui, &mut y, t.appearance);
        let looks = look_names(cx);
        let now = looks.iter().find(|l| l.0 == set.look).unwrap().1;
        row(
            cx.ui,
            &mut y,
            t.theme,
            vec![(choice(now.into()), Effect::Choose(Choice::Look))],
        );
        let now = match set.lang {
            None => t.system,
            Some(Lang::Turkish) => "Türkçe",
            Some(Lang::English) => "English",
        };
        let item = (choice(now.into()), Effect::Choose(Choice::Language));
        row(cx.ui, &mut y, t.language, vec![item]);
        if cfg!(feature = "gpu") {
            let now = if set.gpu { t.gpu } else { t.cpu };
            let item = (choice(now.into()), Effect::Choose(Choice::Renderer));
            row(cx.ui, &mut y, t.renderer, vec![item]);
        }

        heading(cx.ui, &mut y, t.indexed);
        let stores = cx.core.catalog.stores();
        for v in &self.volumes {
            let on = enabled(cx, v);
            let store = stores.iter().find(|s| s.volume.key == v.key);
            let mut name = volume_name(v);
            name += &format!(" · {} · {}", v.filesystem, size(v.total, t.lang));
            let mut items = Vec::new();
            if let Some(s) = store {
                let entries = s.try_index().map_or(0, |x| x.len());
                name += &format!(
                    " · {} {} · {}",
                    count(entries as u64, t.lang),
                    t.entries,
                    status_text(cx, &s.status())
                );
                if let Some(p) = s.problem() {
                    name += &format!(" · {p}");
                }
                if cfg!(windows) && v.filesystem == "NTFS" {
                    let act = Action::FastScan(v.key.clone());
                    items.push((t.fast_scan.to_owned(), Effect::Do(act)));
                }
                let act = Action::Rescan(v.key.clone());
                items.push((t.rebuild.to_owned(), Effect::Do(act)));
            }
            let caption = if on { t.index_on } else { t.index_off };
            let act = Action::Volume(v.key.clone(), !on);
            items.push((caption.to_owned(), Effect::Do(act)));
            let ids = row(cx.ui, &mut y, &name, items);
            toggle(cx.ui, ids[0], on);
        }

        heading(cx.ui, &mut y, t.exclusions);
        for rule in &set.exclusions {
            let act = Action::Include(rule.clone());
            row(
                cx.ui,
                &mut y,
                rule,
                vec![(t.remove.into(), Effect::Do(act))],
            );
        }
        let start = y;
        let folder = Effect::Do(Action::Pick(PickFor::Exclusion));
        let items = vec![
            (t.add.to_owned(), Effect::AddRule),
            (t.choose_folder.to_owned(), folder),
        ];
        let used: f32 = items.iter().map(|i| width(&i.0) + 8.).sum();
        row(cx.ui, &mut y, "", items);
        let rule = field(cx.ui, group, &typed.unwrap_or_default(), t.exclusions_hint);
        cx.ui
            .set_bounds(rule, Rect::new(a.x, start, (wide - used).max(80.), 30.));
        self.rule = Some(rule);

        heading(cx.ui, &mut y, t.limits);
        let l = set.limits;
        let item = (
            choice(whole(l.cpu_percent, t.lang)),
            Effect::Choose(Choice::Cpu),
        );
        row(cx.ui, &mut y, t.cpu_limit, vec![item]);
        let item = (
            choice(size(l.memory, t.lang)),
            Effect::Choose(Choice::Memory),
        );
        row(cx.ui, &mut y, t.memory_limit, vec![item]);
        let io = io_name(cx, l.io_per_second);
        row(
            cx.ui,
            &mut y,
            t.io_limit,
            vec![(choice(io), Effect::Choose(Choice::Io))],
        );
        let state = |on| if on { t.on } else { t.off }.to_owned();
        let on = l.respect_battery;
        let ids = row(cx.ui, &mut y, t.battery, vec![(state(on), Effect::Battery)]);
        toggle(cx.ui, ids[0], on);

        heading(cx.ui, &mut y, t.privacy);
        text(cx.ui, y, wide, t.privacy_note);
        y += ROW;
        let on = set.keep_history;
        let items = vec![
            (t.history_clear.to_owned(), Effect::Do(Action::ClearHistory)),
            (state(on), Effect::History),
        ];
        let ids = row(cx.ui, &mut y, t.keep_history, items);
        toggle(cx.ui, ids[0], on);
        let name = format!(
            "{} · {} · {}",
            t.index_files,
            size(cx.core.catalog.disk_size(), t.lang),
            cx.core.directory.display()
        );
        let item = (t.index_delete.to_owned(), Effect::Do(Action::DeleteIndex));
        row(cx.ui, &mut y, &name, vec![item]);

        heading(cx.ui, &mut y, t.about);
        let about = concat!(
            "Diskara ",
            env!("CARGO_PKG_VERSION"),
            " · Apache-2.0 · Nativyra"
        );
        text(cx.ui, y, wide, about);
        y += ROW;

        self.height = y + self.offset - a.y;
        let limit = (self.height - a.h).max(0.);
        if self.offset > limit {
            self.offset = limit;
            self.build(cx);
            return;
        }
        if let Some((id, _)) = focus.and_then(|i| self.controls.get(i)) {
            cx.ui.input(Input::Focus(*id));
        }
    }
    pub fn scroll(&mut self, cx: &mut Cx, pixels: f64) -> bool {
        let limit = (self.height - self.area.inset(14.).h).max(0.);
        let next = (self.offset + pixels as f32).clamp(0., limit);
        if next == self.offset {
            return false;
        }
        self.offset = next;
        self.build(cx);
        true
    }
    pub fn add_rule(&mut self, cx: &mut Cx) -> bool {
        let Some(id) = self.rule else { return false };
        let text = cx.ui.text(id).unwrap_or_default().trim().to_owned();
        if text.is_empty() {
            return false;
        }
        cx.ui.set_text(id, "");
        cx.out.push(Action::Exclude(text));
        true
    }
    pub fn is_rule(&self, id: Id) -> bool {
        self.rule == Some(id)
    }
    pub fn activate(&mut self, cx: &mut Cx, id: Id) {
        let Some((_, effect)) = self.controls.iter().find(|c| c.0 == id).cloned() else {
            return;
        };
        let t = cx.t;
        match effect {
            Effect::Do(action) => cx.out.push(action),
            Effect::AddRule => {
                self.add_rule(cx);
            }
            Effect::Battery => {
                cx.set.limits.respect_battery ^= true;
                cx.out.push(Action::Save);
            }
            Effect::History => {
                cx.set.keep_history ^= true;
                if !cx.set.keep_history {
                    cx.out.push(Action::ClearHistory);
                }
                cx.out.push(Action::Save);
            }
            Effect::Choose(choice) => {
                let l = cx.set.limits;
                let item = |name: String, on| MenuItem::new(name).checked(on);
                let menu: Vec<_> = match choice {
                    Choice::Look => look_names(cx)
                        .map(|(k, n)| (item(n.into(), k == cx.set.look), Action::Look(k)))
                        .into(),
                    Choice::Language => [
                        (None, t.system),
                        (Some(Lang::Turkish), "Türkçe"),
                        (Some(Lang::English), "English"),
                    ]
                    .map(|(k, n)| (item(n.into(), k == cx.set.lang), Action::Language(k)))
                    .into(),
                    Choice::Renderer => [(false, t.cpu), (true, t.gpu)]
                        .map(|(k, n)| (item(n.into(), k == cx.set.gpu), Action::Gpu(k)))
                        .into(),
                    Choice::Cpu => [10, 25, 50, 75, 100]
                        .map(|v| (item(whole(v, t.lang), v == l.cpu_percent), Action::Cpu(v)))
                        .into(),
                    Choice::Memory => [256 << 20, 512 << 20, 1 << 30, 2 << 30, 4 << 30]
                        .map(|v| (item(size(v, t.lang), v == l.memory), Action::Memory(v)))
                        .into(),
                    Choice::Io => [0, 10 << 20, 50 << 20, 200 << 20]
                        .map(|v| (item(io_name(cx, v), v == l.io_per_second), Action::Io(v)))
                        .into(),
                };
                cx.out.push(Action::Menu(menu, below(cx.ui, id), 220.));
            }
        }
    }
}
fn look_names(cx: &Cx) -> [(Look, &'static str); 4] {
    let t = cx.t;
    [
        (Look::System, t.system),
        (Look::Light, t.light),
        (Look::Dark, t.dark),
        (Look::Contrast, t.contrast),
    ]
}
fn io_name(cx: &Cx, v: u64) -> String {
    if v == 0 {
        cx.t.unlimited.into()
    } else {
        format!("{}/s", size(v, cx.t.lang))
    }
}
