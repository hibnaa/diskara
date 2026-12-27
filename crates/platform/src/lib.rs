//! Operating system adapters. Everything above this crate is portable.
//!
//! The engine only sees [`Entry`] records, [`Volume`] descriptions and
//! [`Signal`]s naming directories that need to be listed again.
use std::{
    io,
    path::{Path, PathBuf},
    time::Duration,
};

pub mod mft;
#[cfg(unix)]
mod unix;
#[cfg(windows)]
mod windows;
#[cfg(unix)]
use unix as sys;
#[cfg(windows)]
use windows as sys;

/// Attribute bits stored with every indexed entry.
pub mod flags {
    pub const DIR: u16 = 1;
    pub const HIDDEN: u16 = 1 << 1;
    pub const SYSTEM: u16 = 1 << 2;
    /// Symbolic link, junction or mount point. Never descended into.
    pub const LINK: u16 = 1 << 3;
    /// Content lives elsewhere (cloud placeholder). Reading would download it.
    pub const OFFLINE: u16 = 1 << 4;
    pub const SPARSE: u16 = 1 << 5;
    pub const COMPRESSED: u16 = 1 << 6;
    /// The directory could not be listed.
    pub const DENIED: u16 = 1 << 7;
    /// The directory was skipped by a user rule.
    pub const EXCLUDED: u16 = 1 << 8;
}

/// Metadata delivered by one directory listing, without opening the file.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Entry {
    pub name: String,
    /// Stable identity within the volume. Hard links share it.
    pub id: u64,
    pub size: u64,
    pub allocated: u64,
    /// Seconds since 1970, saturating at both ends of the `u32` range.
    pub created: u32,
    pub modified: u32,
    pub flags: u16,
}
impl Entry {
    pub fn is_dir(&self) -> bool {
        self.flags & flags::DIR != 0
    }
}

/// The seam used to inject failures and synthetic trees in tests.
pub trait FileSystem: Send + Sync {
    /// Append the children of `dir`. Entries read before an error are kept.
    fn list(&self, dir: &Path, out: &mut Vec<Entry>) -> io::Result<()>;
    fn stat(&self, path: &Path) -> io::Result<Entry>;
}

/// The operating system's own file systems.
#[derive(Clone, Copy, Default)]
pub struct Native;
impl FileSystem for Native {
    fn list(&self, dir: &Path, out: &mut Vec<Entry>) -> io::Result<()> {
        sys::list(dir, out)
    }
    fn stat(&self, path: &Path) -> io::Result<Entry> {
        sys::stat(path)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Medium {
    /// Seek penalty: one reader at a time.
    Rotational,
    Solid,
    Nvme,
    Unknown,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Fixed,
    Removable,
    Network,
}
#[derive(Clone, Debug)]
pub struct Volume {
    /// Survives drive letter changes. Used to name the index file.
    pub key: String,
    pub root: PathBuf,
    pub label: String,
    pub filesystem: String,
    pub kind: Kind,
    pub medium: Medium,
    pub total: u64,
    pub free: u64,
    /// Allocation unit in bytes.
    pub cluster: u32,
}
pub fn volumes() -> Vec<Volume> {
    sys::volumes()
}

/// Position in a persistent change journal.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Position {
    pub journal: u64,
    pub next: i64,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Signal {
    /// List the directory with this identity again.
    Directory(u64),
    /// List the directory at this path again.
    Path(PathBuf),
    /// Changes were lost. Only a full scan is reliable.
    Rescan,
}
/// Source of coalesced change notifications for one volume.
pub trait Changes: Send {
    /// Wait up to `timeout` for changes and append deduplicated signals.
    fn poll(&mut self, timeout: Duration, out: &mut Vec<Signal>) -> io::Result<()>;
    /// Everything before this position has been delivered by `poll`.
    fn position(&self) -> Option<Position>;
}
/// Current end of the volume's persistent journal, if it has a readable one.
pub fn journal_position(root: &Path) -> Option<Position> {
    sys::journal_position(root)
}
/// Follow changes under `root`. With `since`, resume a persistent journal and
/// fail when the history is no longer complete. `directories` seeds adapters
/// that need one watch per directory.
pub fn watch(
    root: &Path,
    since: Option<Position>,
    directories: &mut dyn Iterator<Item = PathBuf>,
) -> io::Result<Box<dyn Changes>> {
    sys::watch(root, since, directories)
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Conditions {
    pub on_battery: bool,
    pub battery_saver: bool,
    pub memory_total: u64,
    pub memory_available: u64,
}
pub fn conditions() -> Conditions {
    sys::conditions()
}
/// Lower CPU and I/O priority of the calling thread, or restore it.
pub fn background(enabled: bool) {
    sys::background(enabled)
}

/// Counters for the current process.
#[derive(Clone, Copy, Debug, Default)]
pub struct Usage {
    pub cpu: Duration,
    pub resident: u64,
    pub peak_resident: u64,
    pub private: u64,
    pub read: u64,
    pub written: u64,
}
pub fn usage() -> Usage {
    sys::usage()
}

/// Show the file selected in the desktop's file manager.
pub fn reveal(path: &Path) -> io::Result<()> {
    sys::reveal(path)
}
/// Open with the default application.
pub fn open(path: &Path) -> io::Result<()> {
    sys::open(path)
}
/// Blocks until the user has chosen. Call from a dedicated thread.
pub fn pick_folder(title: &str) -> Option<PathBuf> {
    sys::pick_folder(title)
}
/// Directory for indexes and settings. Not created here.
pub fn data_dir() -> Option<PathBuf> {
    sys::data_dir()
}
pub fn is_elevated() -> bool {
    sys::is_elevated()
}
/// True when the desktop asks applications to use Turkish.
pub fn prefers_turkish() -> bool {
    sys::prefers_turkish()
}
/// Open for one pass from start to end without recalling cloud content.
pub fn open_sequential(path: &Path) -> io::Result<std::fs::File> {
    sys::open_sequential(path)
}
/// Seconds to add to UTC for local time at the given moment.
pub fn local_offset(seconds: u32) -> i32 {
    sys::local_offset(seconds)
}
/// Flush the file and atomically replace `to` with it.
pub fn replace(from: &Path, to: &Path) -> io::Result<()> {
    sys::replace(from, to)
}

#[cfg(windows)]
pub use windows::elevate;
