//! Colors, formatting and small drawing helpers.
use crate::{
    lang::{Lang, Texts},
    settings::Look,
};
use nativyra::{
    Align, Column, Id, Ink, Kind, Paint, Piece, Rect, Style, SystemPreferences, Theme, Track, Ui,
};

const LIGHT: Theme = Theme {
    background: 0xf5f6f8,
    foreground: 0x1b1f27,
    surface: 0xffffff,
    secondary: 0xe1e5eb,
    accent: 0x1f5fc4,
    on_accent: 0xffffff,
    focus: 0xb04e00,
    radius: 6.,
};
const DARK: Theme = Theme {
    background: 0x17191d,
    foreground: 0xe9ebef,
    surface: 0x1f2227,
    secondary: 0x2e333b,
    accent: 0x7ab0ff,
    on_accent: 0x0a1c36,
    focus: 0xffc46b,
    radius: 6.,
};
pub fn theme(look: Look, system: &SystemPreferences) -> Theme {
    match look {
        Look::Light => LIGHT,
        Look::Dark => DARK,
        Look::Contrast => Theme::CONTRAST,
        Look::System if system.high_contrast => Theme::CONTRAST,
        Look::System if system.dark => DARK,
        Look::System => LIGHT,
    }
}

pub const TEXT: f32 = 13.;
/// Groups that need a color in the usage map. Three hues stay distinct for
/// color-blind readers in any arrangement, so everything else is neutral.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Class {
    Media,
    Archive,
    Program,
    Other,
}
impl Class {
    pub const ALL: [Self; 4] = [Self::Media, Self::Archive, Self::Program, Self::Other];
    pub fn of(folded_name: &str) -> Self {
        let Some((_, e)) = folded_name.rsplit_once('.') else {
            return Self::Other;
        };
        // Compared after folding, where every i has a dot.
        let any = |list: &str| list.split(' ').any(|x| x == e);
        if any(
            "mp4 mkv avi mov wmv webm m4v mpg mpeg ts mp3 flac wav ogg opus m4a aac wma jpg jpeg \
             png gif bmp tif tiff webp heic avif psd raw cr2 nef dng svg ico",
        ) {
            Self::Media
        } else if any(
            "zip 7z rar gz xz bz2 zst tar tgz cab iso img vhd vhdx vmdk qcow2 wim esd jar apk \
             msi msix nupkg deb rpm dmg pak",
        ) {
            Self::Archive
        } else if any("exe dll sys so dylib lib a o obj rlib rmeta pdb wasm node pyd mui efi") {
            Self::Program
        } else {
            Self::Other
        }
    }
    pub fn label(self, t: &Texts) -> &'static str {
        match self {
            Self::Media => t.media,
            Self::Archive => t.archives,
            Self::Program => t.programs,
            Self::Other => t.other,
        }
    }
    pub fn ink(self, theme: &Theme) -> Ink {
        let dark = is_dark(theme);
        match self {
            Self::Media => Ink::Rgb(if dark { 0x338ced } else { 0x257de0 }),
            Self::Archive => Ink::Rgb(if dark { 0xe76624 } else { 0xf47230 }),
            Self::Program => Ink::Rgb(if dark { 0x00a888 } else { 0x00b894 }),
            Self::Other => Ink::Rgb(if dark { 0x6a717d } else { 0xaab1bd }),
        }
    }
}
pub fn is_dark(t: &Theme) -> bool {
    let c = t.background;
    ((c >> 16) & 255) + ((c >> 8) & 255) + (c & 255) < 384
}

pub fn count(n: u64, lang: Lang) -> String {
    let digits = n.to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(if lang == Lang::Turkish { '.' } else { ',' });
        }
        out.push(c);
    }
    out
}
pub fn size(bytes: u64, lang: Lang) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut value = bytes as f64;
    let mut unit = 0;
    // 1023.95 would otherwise be shown as 1024.0 of the smaller unit.
    while value >= 1023.95 && unit + 1 < UNITS.len() {
        value /= 1024.;
        unit += 1;
    }
    let digits = usize::from(unit > 0 && value < 99.95);
    let s = format!("{value:.digits$} {}", UNITS[unit]);
    if lang == Lang::Turkish {
        s.replace('.', ",")
    } else {
        s
    }
}
pub fn percent(part: u64, whole: u64, lang: Lang) -> String {
    let p = part as f64 / whole.max(1) as f64 * 100.;
    match lang {
        Lang::Turkish => format!("%{p:.1}").replace('.', ","),
        Lang::English => format!("{p:.1}%"),
    }
}
/// Whole percent, written as in the language.
pub fn whole(p: u32, lang: Lang) -> String {
    match lang {
        Lang::Turkish => format!("%{p}"),
        Lang::English => format!("{p}%"),
    }
}
pub fn date(seconds: u32) -> String {
    if seconds == 0 {
        "–".into()
    } else {
        diskara_engine::time::format(seconds)
    }
}

/// Room for a button with this text.
pub fn width(text: &str) -> f32 {
    text.chars().count() as f32 * 7.2 + 24.
}
pub fn fixed(w: f32) -> Track {
    Track::new(w, w, 0.).unwrap()
}
pub fn flexible(min: f32, weight: f32) -> Track {
    Track::new(min, f32::INFINITY, weight).unwrap()
}

/// A column that the user can make narrower and wider.
pub fn column(title: &str, track: Track) -> Column {
    Column::new(title, track).resizable(48.0..=2000.)
}

pub fn button(ui: &mut Ui, parent: Id, text: &str) -> Id {
    let id = ui.button(text, Style::Secondary);
    ui.set_font(id, TEXT, Align::Center, true);
    ui.set_parent(id, Some(parent));
    id
}
pub fn label(ui: &mut Ui, parent: Id, text: &str) -> Id {
    let id = ui.label(text, TEXT, Align::Start);
    ui.set_font(id, TEXT, Align::Start, true);
    ui.set_parent(id, Some(parent));
    id
}
pub fn field(ui: &mut Ui, parent: Id, value: &str, hint: &str) -> Id {
    // Stored text can only be rejected when it was edited by hand.
    let id = ui
        .text_input(value)
        .or_else(|| ui.text_input(""))
        .expect("an empty value is valid");
    ui.set_font(id, 14., Align::Start, false);
    ui.set_parent(id, Some(parent));
    hint_field(ui, id, hint);
    id
}
pub fn hint_field(ui: &mut Ui, id: Id, hint: &str) {
    ui.set_placeholder(id, hint);
    ui.set_name(id, hint);
}
pub fn toggle(ui: &mut Ui, id: Id, on: bool) {
    ui.set_style(id, if on { Style::Accent } else { Style::Secondary });
    ui.set_kind(id, Kind::Toggle(on));
}

/// Places controls on one line from both ends.
pub struct Line {
    pub y: f32,
    pub h: f32,
    left: f32,
    right: f32,
}
const GAP: f32 = 8.;
impl Line {
    pub fn new(area: Rect, y: f32, h: f32) -> Self {
        Self {
            y,
            h,
            left: area.x,
            right: area.x + area.w,
        }
    }
    pub fn left(&mut self, ui: &mut Ui, id: Id, w: f32) {
        let w = w.min((self.right - self.left).max(0.));
        ui.set_bounds(id, Rect::new(self.left, self.y, w, self.h));
        self.left += w + GAP;
    }
    pub fn right(&mut self, ui: &mut Ui, id: Id, w: f32) {
        let w = w.min((self.right - self.left).max(0.));
        self.right -= w;
        ui.set_bounds(id, Rect::new(self.right, self.y, w, self.h));
        self.right -= GAP;
    }
    pub fn rest(&mut self, ui: &mut Ui, id: Id) {
        self.left(ui, id, f32::INFINITY);
    }
}

/// Folder or file symbol, returns the space it takes.
pub fn icon(out: &mut Vec<Piece>, x: f32, height: f32, folder: bool) -> f32 {
    let y = (height - 14.) / 2.;
    if folder {
        let paint = Paint(Ink::Rgb(0xd9a03a), 255);
        out.push(Piece::fill(Rect::new(x, y, 7., 5.), 1.5, paint));
        out.push(Piece::fill(Rect::new(x, y + 2., 15., 11.), 2., paint));
    } else {
        let paint = Paint(Ink::Foreground, 75);
        out.push(Piece::fill(Rect::new(x + 2., y, 11., 14.), 2., paint));
        let line = Paint(Ink::Background, 220);
        for i in 0..3 {
            let y = y + 3.5 + i as f32 * 3.;
            out.push(Piece::fill(Rect::new(x + 4.5, y, 6., 1.), 0., line));
        }
    }
    22.
}

/// Window icon: a disk ring with a search handle.
pub fn app_icon(n: u32) -> Vec<u8> {
    let mut out = Vec::with_capacity((n * n * 4) as usize);
    let s = n as f32;
    for y in 0..n {
        for x in 0..n {
            // Four samples per axis are enough at icon sizes.
            let mut sum = [0f32; 4];
            for i in 0..16 {
                let px = (x as f32 + (i % 4) as f32 / 4. + 0.125) / s;
                let py = (y as f32 + (i / 4) as f32 / 4. + 0.125) / s;
                if let Some(c) = sample(px, py) {
                    for (a, b) in sum.iter_mut().zip([c[0], c[1], c[2], 255.]) {
                        *a += b;
                    }
                }
            }
            let covered = sum[3] / 255.;
            for v in &sum[..3] {
                out.push((v / covered.max(1.)) as u8);
            }
            out.push((sum[3] / 16.) as u8);
        }
    }
    out
}
fn sample(x: f32, y: f32) -> Option<[f32; 3]> {
    let (dx, dy) = (x - 0.42, y - 0.42);
    let r = dx.hypot(dy);
    let blue = [31., 95., 196.];
    if r < 0.40 {
        // Three used segments of the disk.
        let angle = dy.atan2(dx);
        return Some(if r > 0.32 {
            blue
        } else if r < 0.08 {
            [255.; 3]
        } else if angle > 0.4 && angle < 2.2 {
            [244., 114., 48.]
        } else if (-1.6..=0.4).contains(&angle) {
            [0., 184., 148.]
        } else {
            [122., 176., 255.]
        });
    }
    // Handle from the ring to the lower right corner.
    let along = (dx + dy) * std::f32::consts::FRAC_1_SQRT_2;
    let across = (dx - dy).abs() * std::f32::consts::FRAC_1_SQRT_2;
    (along > 0.36 && along < 0.74 && across < 0.07).then_some(blue)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn numbers_follow_the_language() {
        assert_eq!(count(3_462_307, Lang::Turkish), "3.462.307");
        assert_eq!(count(999, Lang::English), "999");
        assert_eq!(count(1000, Lang::English), "1,000");
        assert_eq!(size(0, Lang::English), "0 B");
        assert_eq!(size(1536, Lang::Turkish), "1,5 KB");
        assert_eq!(size((1 << 20) - 1, Lang::English), "1.0 MB");
        assert_eq!(size(250 << 30, Lang::English), "250 GB");
        assert_eq!(percent(1, 3, Lang::Turkish), "%33,3");
        assert_eq!(percent(0, 0, Lang::English), "0.0%");
    }
    #[test]
    fn system_look_follows_contrast_before_dark() {
        let mut system = SystemPreferences::default();
        assert_eq!(theme(Look::System, &system), LIGHT);
        system.dark = true;
        assert_eq!(theme(Look::System, &system), DARK);
        system.high_contrast = true;
        assert_eq!(theme(Look::System, &system), Theme::CONTRAST);
        assert_eq!(theme(Look::Light, &system), LIGHT);
    }
    #[test]
    fn classes_and_icon() {
        assert_eq!(Class::of("tatil.mp4"), Class::Media);
        assert_eq!(Class::of("a.tar.gz"), Class::Archive);
        assert_eq!(Class::of("kernel32.dll"), Class::Program);
        assert_eq!(Class::of("makefile"), Class::Other);
        let icon = app_icon(32);
        assert_eq!(icon.len(), 32 * 32 * 4);
        assert_eq!(icon[3], 0, "transparent corner");
        assert_eq!(icon[(13 * 32 + 13) * 4 + 3], 255);
    }
}
