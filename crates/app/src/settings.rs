//! Preferences in a small `key = value` file. Unknown keys and damaged
//! values are ignored, so older and newer versions can share a file.
use crate::lang::Lang;
use diskara_engine::governor::Limits;
use std::{collections::BTreeMap, fmt::Write, io, path::Path};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Look {
    #[default]
    System,
    Light,
    Dark,
    Contrast,
}
#[derive(Clone, Debug, PartialEq)]
pub struct Settings {
    pub look: Look,
    /// Follows the system when unset.
    pub lang: Option<Lang>,
    pub gpu: bool,
    pub limits: Limits,
    pub exclusions: Vec<String>,
    /// Explicit choices by volume key. Fixed disks are on by default.
    pub volumes: BTreeMap<String, bool>,
    pub keep_history: bool,
    /// Most recent first.
    pub history: Vec<String>,
    pub show_hidden: bool,
    pub size: (u32, u32),
}
impl Default for Settings {
    fn default() -> Self {
        Self {
            look: Look::System,
            lang: None,
            gpu: false,
            limits: Limits::default(),
            exclusions: Vec::new(),
            volumes: BTreeMap::new(),
            keep_history: true,
            history: Vec::new(),
            show_hidden: true,
            size: (1180, 760),
        }
    }
}
const HISTORY: usize = 50;
const LOOKS: [(Look, &str); 4] = [
    (Look::System, "system"),
    (Look::Light, "light"),
    (Look::Dark, "dark"),
    (Look::Contrast, "contrast"),
];

impl Settings {
    pub fn parse(text: &str) -> Self {
        let mut s = Self::default();
        for line in text.lines() {
            let Some((key, value)) = line.split_once('=') else {
                continue;
            };
            let (key, value) = (key.trim(), value.trim());
            let flag = value == "yes";
            match key {
                "theme" => {
                    if let Some(l) = LOOKS.iter().find(|l| l.1 == value) {
                        s.look = l.0;
                    }
                }
                "language" => {
                    s.lang = match value {
                        "tr" => Some(Lang::Turkish),
                        "en" => Some(Lang::English),
                        _ => None,
                    }
                }
                "gpu" => s.gpu = flag,
                "cpu-percent" => {
                    if let Ok(v) = value.parse::<u32>() {
                        s.limits.cpu_percent = v.clamp(5, 100);
                    }
                }
                "index-memory" => {
                    if let Ok(v) = value.parse::<u64>() {
                        s.limits.memory = v.max(64 << 20);
                    }
                }
                "io-per-second" => s.limits.io_per_second = value.parse().unwrap_or(0),
                "respect-battery" => s.limits.respect_battery = flag,
                "exclude" if !value.is_empty() => s.exclusions.push(value.into()),
                "keep-history" => s.keep_history = flag,
                "history" if !value.is_empty() && s.history.len() < HISTORY => {
                    s.history.push(value.into())
                }
                "show-hidden" => s.show_hidden = flag,
                "window" => {
                    if let Some((w, h)) = value.split_once('x')
                        && let (Ok(w), Ok(h)) = (w.parse::<u32>(), h.parse::<u32>())
                    {
                        s.size = (w.clamp(760, 8000), h.clamp(480, 8000));
                    }
                }
                _ => {
                    if let Some(volume) = key.strip_prefix("volume.") {
                        s.volumes.insert(volume.into(), flag);
                    }
                }
            }
        }
        s
    }
    pub fn format(&self) -> String {
        let yes = |v| if v { "yes" } else { "no" };
        let look = LOOKS.iter().find(|l| l.0 == self.look).unwrap().1;
        let lang = match self.lang {
            Some(Lang::Turkish) => "tr",
            Some(Lang::English) => "en",
            None => "system",
        };
        let l = &self.limits;
        let mut out = format!(
            "theme = {look}\nlanguage = {lang}\ngpu = {}\ncpu-percent = {}\nindex-memory = {}\n\
             io-per-second = {}\nrespect-battery = {}\nkeep-history = {}\nshow-hidden = {}\n\
             window = {}x{}\n",
            yes(self.gpu),
            l.cpu_percent,
            l.memory,
            l.io_per_second,
            yes(l.respect_battery),
            yes(self.keep_history),
            yes(self.show_hidden),
            self.size.0,
            self.size.1,
        );
        for (key, on) in &self.volumes {
            let _ = writeln!(out, "volume.{key} = {}", yes(*on));
        }
        for rule in &self.exclusions {
            let _ = writeln!(out, "exclude = {rule}");
        }
        for query in &self.history {
            let _ = writeln!(out, "history = {query}");
        }
        out
    }
    pub fn load(directory: &Path) -> Self {
        std::fs::read_to_string(directory.join(FILE))
            .map(|s| Self::parse(&s))
            .unwrap_or_default()
    }
    pub fn save(&self, directory: &Path) -> io::Result<()> {
        std::fs::create_dir_all(directory)?;
        let new = directory.join("settings.new");
        std::fs::write(&new, self.format())?;
        diskara_platform::replace(&new, &directory.join(FILE))
    }
    pub fn remember(&mut self, query: &str) {
        let query = query.trim();
        if !self.keep_history || query.is_empty() {
            return;
        }
        self.history.retain(|q| q != query);
        self.history.insert(0, query.into());
        self.history.truncate(HISTORY);
    }
}
const FILE: &str = "settings.conf";

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn roundtrip_and_damaged_values() {
        let mut s = Settings {
            look: Look::Dark,
            lang: Some(Lang::Turkish),
            gpu: true,
            exclusions: vec!["C:\\Özel = klasör".into(), "node_modules".into()],
            keep_history: true,
            ..Default::default()
        };
        s.volumes.insert("abc-1".into(), false);
        s.remember("size:>1mb = x");
        s.remember("b");
        s.remember("size:>1mb = x");
        assert_eq!(s.history, ["size:>1mb = x", "b"]);
        assert_eq!(Settings::parse(&s.format()), s);
        let bad = "theme = pink\ncpu-percent = 900\nwindow = 1x1\nindex-memory = -1\n???\nnew = 1";
        let d = Settings::parse(bad);
        assert_eq!(d.look, Look::System);
        assert_eq!(d.limits.cpu_percent, 100);
        assert_eq!(d.size, (760, 480));
        assert_eq!(d.limits.memory, Settings::default().limits.memory);
        let mut off = Settings {
            keep_history: false,
            ..Default::default()
        };
        off.remember("secret");
        assert!(off.history.is_empty());
    }
}
