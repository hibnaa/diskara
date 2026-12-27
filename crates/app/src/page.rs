//! What pages share: their context and the requests they can make.
use crate::{lang::Texts, settings::Look, settings::Settings, shared::Core};
use diskara_engine::{query::Kinds, text::Encoding, usage::Format};
use nativyra::{Id, MenuItem, Ui};
use std::{path::PathBuf, sync::Arc};

pub struct Cx<'a> {
    pub ui: &'a mut Ui,
    pub set: &'a mut Settings,
    pub core: &'a Arc<Core>,
    pub t: &'static Texts,
    pub out: &'a mut Vec<Action>,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Page {
    Files,
    Content,
    Disk,
    Settings,
}
impl Page {
    pub const ALL: [Self; 4] = [Self::Files, Self::Content, Self::Disk, Self::Settings];
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PickFor {
    Place(Page),
    Exclusion,
    Export { format: Format, files: bool },
}
#[derive(Clone)]
pub enum Action {
    /// Items with the action each one triggers, below or at a position.
    Menu(Vec<(MenuItem, Action)>, (f32, f32), f32),
    Open(PathBuf),
    Reveal(PathBuf),
    Copy(String),
    /// Limit a page to a folder, or to everything. Shows the page.
    Place(Page, Option<PathBuf>),
    Pick(PickFor),
    /// Replace or remove a filter such as `size:` in the name query.
    Filter(&'static str, &'static str),
    Kinds(Kinds),
    Query(String),
    ClearHistory,
    Encoding(Encoding),
    LargestFile(u64),
    Look(Look),
    Language(Option<crate::lang::Lang>),
    Gpu(bool),
    Cpu(u32),
    Memory(u64),
    Io(u64),
    Exclude(String),
    Include(String),
    Volume(String, bool),
    Rescan(String),
    FastScan(String),
    DeleteIndex,
    /// Settings changed in place.
    Save,
    Notice(String),
}

/// Menu listing indexed volumes and a folder picker.
pub fn place_menu(
    cx: &Cx,
    page: Page,
    current: &Option<PathBuf>,
    all: bool,
) -> Vec<(MenuItem, Action)> {
    let mut items = Vec::new();
    if all {
        let item = MenuItem::new(cx.t.all_disks).checked(current.is_none());
        items.push((item, Action::Place(page, None)));
    }
    for store in cx.core.catalog.stores() {
        let v = &store.volume;
        let item = MenuItem::new(volume_name(v)).checked(current.as_ref() == Some(&v.root));
        items.push((item, Action::Place(page, Some(v.root.clone()))));
    }
    if let Some(folder) = current
        && !cx
            .core
            .catalog
            .stores()
            .iter()
            .any(|s| s.volume.root == *folder)
    {
        let item = MenuItem::new(folder.to_string_lossy()).checked(true);
        items.push((item, Action::Place(page, Some(folder.clone()))));
    }
    let pick = Action::Pick(PickFor::Place(page));
    items.push((MenuItem::new(cx.t.choose_folder).hint("Ctrl+O"), pick));
    items
}
pub fn volume_name(v: &diskara_platform::Volume) -> String {
    let root = v.root.to_string_lossy();
    let root = if root.len() > 1 {
        root.trim_end_matches(['\\', '/'])
    } else {
        &root
    };
    if v.label.is_empty() {
        root.into()
    } else {
        format!("{root} {}", v.label)
    }
}
/// Caption of the button that opens the place menu.
pub fn place_name(cx: &Cx, place: &Option<PathBuf>, none: &str) -> String {
    match place {
        None => format!("{none} ▾"),
        Some(p) => {
            let stores = cx.core.catalog.stores();
            match stores.iter().find(|s| s.volume.root == *p) {
                Some(s) => format!("{} ▾", volume_name(&s.volume)),
                None => {
                    let name = p.file_name().unwrap_or(p.as_os_str());
                    format!("{} ▾", name.to_string_lossy())
                }
            }
        }
    }
}
/// Position for a menu below a control.
pub fn below(ui: &Ui, id: Id) -> (f32, f32) {
    let r = ui.bounds(id).unwrap_or_default();
    (r.x, r.y + r.h + 2.)
}
/// Menu for a file or folder in any result list.
pub fn entry_menu(cx: &Cx, path: PathBuf, folder: bool) -> Vec<(MenuItem, Action)> {
    let t = cx.t;
    let name = path.file_name().unwrap_or(path.as_os_str());
    let name = name.to_string_lossy().into_owned();
    let text = path.to_string_lossy().into_owned();
    let mut items = vec![
        (
            MenuItem::new(t.open).hint("Enter"),
            Action::Open(path.clone()),
        ),
        (
            MenuItem::new(t.reveal).hint("Ctrl+Enter"),
            Action::Reveal(path.clone()),
        ),
        (
            MenuItem::new(t.copy_path).hint("Ctrl+C"),
            Action::Copy(text.clone()),
        ),
        (MenuItem::new(t.copy_name), Action::Copy(name)),
    ];
    if folder {
        let here = |page| Action::Place(page, Some(path.clone()));
        items.push((MenuItem::new(t.search_here), here(Page::Files)));
        items.push((MenuItem::new(t.content_here), here(Page::Content)));
        items.push((MenuItem::new(t.analyze_here), here(Page::Disk)));
        items.push((MenuItem::new(t.exclude_here), Action::Exclude(text)));
    }
    items
}
/// Detects a second activation of the same row.
#[derive(Default)]
pub struct DoubleClick(Option<(usize, std::time::Instant)>);
impl DoubleClick {
    pub fn click(&mut self, row: usize) -> bool {
        let now = std::time::Instant::now();
        let double = self.0.is_some_and(|(r, at)| {
            r == row && now.duration_since(at) < std::time::Duration::from_millis(450)
        });
        self.0 = (!double).then_some((row, now));
        double
    }
}
