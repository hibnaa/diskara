//! Linux adapters. Other Unix systems get listing without change tracking.
use crate::{Changes, Conditions, Entry, Kind, Medium, Position, Signal, Usage, Volume, flags};
use std::{
    collections::HashSet,
    fs, io,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::Duration,
};

fn entry(name: String, m: &fs::Metadata) -> Entry {
    let mut f = 0;
    if m.is_dir() {
        f |= flags::DIR
    }
    if m.file_type().is_symlink() {
        f |= flags::LINK
    }
    if name.starts_with('.') {
        f |= flags::HIDDEN
    }
    let allocated = m.blocks() * 512;
    if m.is_file() && allocated + 4096 < m.size() {
        f |= flags::SPARSE
    }
    let seconds = |t: io::Result<std::time::SystemTime>| {
        t.ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map_or(0, |d| d.as_secs().min(u32::MAX.into()) as u32)
    };
    Entry {
        name,
        id: m.ino(),
        size: if m.is_dir() { 0 } else { m.size() },
        allocated: if m.is_dir() { 0 } else { allocated },
        created: seconds(m.created()),
        modified: seconds(m.modified()),
        flags: f,
    }
}
pub fn list(dir: &Path, out: &mut Vec<Entry>) -> io::Result<()> {
    let device = fs::symlink_metadata(dir)?.dev();
    for child in fs::read_dir(dir)? {
        let child = child?;
        // A file removed since the directory was read is not an error.
        let Ok(m) = child.metadata() else { continue };
        let mut e = entry(child.file_name().to_string_lossy().into_owned(), &m);
        if m.dev() != device {
            // Another file system is mounted here.
            e.flags |= flags::LINK;
        }
        out.push(e);
    }
    Ok(())
}
pub fn stat(path: &Path) -> io::Result<Entry> {
    let name = path.file_name().unwrap_or(path.as_os_str());
    Ok(entry(
        name.to_string_lossy().into_owned(),
        &fs::symlink_metadata(path)?,
    ))
}

fn unescape(s: &str) -> String {
    s.replace("\\040", " ")
        .replace("\\011", "\t")
        .replace("\\134", "\\")
}
pub fn volumes() -> Vec<Volume> {
    let mounts = fs::read_to_string("/proc/self/mounts").unwrap_or_default();
    let mut out: Vec<Volume> = Vec::new();
    let mut devices = HashSet::new();
    for line in mounts.lines() {
        let mut f = line.split(' ');
        let (Some(device), Some(root), Some(filesystem)) = (f.next(), f.next(), f.next()) else {
            continue;
        };
        let network = matches!(filesystem, "nfs" | "nfs4" | "cifs" | "9p" | "sshfs");
        let known = matches!(
            filesystem,
            "ext2"
                | "ext3"
                | "ext4"
                | "xfs"
                | "btrfs"
                | "f2fs"
                | "zfs"
                | "vfat"
                | "exfat"
                | "ntfs3"
                | "fuseblk"
                | "bcachefs"
        );
        let root = PathBuf::from(unescape(root));
        let Ok(m) = fs::metadata(&root) else { continue };
        if !(known || network) || !m.is_dir() || !devices.insert(m.dev()) {
            continue;
        }
        let mut s: libc::statvfs = unsafe { std::mem::zeroed() };
        let Ok(c) = std::ffi::CString::new(root.as_os_str().as_encoded_bytes()) else {
            continue;
        };
        // SAFETY: NUL-terminated path and a correctly typed output.
        if unsafe { libc::statvfs(c.as_ptr(), &mut s) } != 0 {
            continue;
        }
        let block = format!(
            "/sys/dev/block/{}:{}",
            libc::major(m.dev()),
            libc::minor(m.dev())
        );
        let queue = |p: &str| {
            fs::read_to_string(format!("{block}/queue/{p}"))
                .or_else(|_| fs::read_to_string(format!("{block}/../queue/{p}")))
                .ok()
        };
        out.push(Volume {
            key: format!(
                "{}-{:x}",
                filesystem,
                device
                    .bytes()
                    .chain(root.as_os_str().as_encoded_bytes().iter().copied())
                    .fold(0xcbf29ce484222325u64, |h, b| (h ^ u64::from(b))
                        .wrapping_mul(0x100000001b3))
            ),
            label: String::new(),
            filesystem: filesystem.into(),
            kind: if network { Kind::Network } else { Kind::Fixed },
            medium: match queue("rotational").as_deref().map(str::trim) {
                Some("1") => Medium::Rotational,
                Some("0") if device.starts_with("/dev/nvme") => Medium::Nvme,
                Some("0") => Medium::Solid,
                _ => Medium::Unknown,
            },
            total: s.f_blocks * s.f_frsize,
            free: s.f_bavail * s.f_frsize,
            cluster: 512,
            root,
        });
    }
    out
}

pub fn journal_position(_: &Path) -> Option<Position> {
    None
}

#[cfg(target_os = "linux")]
mod inotify {
    use super::*;
    use std::{
        collections::HashMap,
        os::fd::{AsRawFd, FromRawFd, OwnedFd},
        time::Instant,
    };

    /// inotify needs a watch per directory. fanotify covers whole file
    /// systems but requires CAP_SYS_ADMIN, which this program never asks for.
    pub struct Inotify {
        fd: OwnedFd,
        paths: HashMap<i32, PathBuf>,
        buffer: Vec<u32>,
        lost: bool,
    }
    impl Inotify {
        pub fn new(dirs: &mut dyn Iterator<Item = PathBuf>) -> io::Result<Self> {
            // SAFETY: a successful call returns a new descriptor.
            let fd = unsafe {
                let fd = libc::inotify_init1(libc::IN_NONBLOCK | libc::IN_CLOEXEC);
                if fd < 0 {
                    return Err(io::Error::last_os_error());
                }
                OwnedFd::from_raw_fd(fd)
            };
            let mut this = Self {
                fd,
                paths: HashMap::new(),
                buffer: vec![0; 16 * 1024],
                lost: false,
            };
            for dir in dirs {
                match this.add(dir) {
                    // The per-user watch limit is reached.
                    Err(e) if e.raw_os_error() == Some(libc::ENOSPC) => return Err(e),
                    _ => {}
                }
            }
            Ok(this)
        }
        fn add(&mut self, dir: PathBuf) -> io::Result<()> {
            let c = std::ffi::CString::new(dir.as_os_str().as_encoded_bytes())?;
            // SAFETY: valid descriptor and NUL-terminated path.
            let id = unsafe {
                libc::inotify_add_watch(
                    self.fd.as_raw_fd(),
                    c.as_ptr(),
                    libc::IN_CREATE
                        | libc::IN_DELETE
                        | libc::IN_MOVED_FROM
                        | libc::IN_MOVED_TO
                        | libc::IN_CLOSE_WRITE
                        | libc::IN_ATTRIB
                        | libc::IN_ONLYDIR
                        | libc::IN_DONT_FOLLOW,
                )
            };
            if id < 0 {
                return Err(io::Error::last_os_error());
            }
            self.paths.insert(id, dir);
            Ok(())
        }
    }
    impl Changes for Inotify {
        fn poll(&mut self, timeout: Duration, out: &mut Vec<Signal>) -> io::Result<()> {
            let end = Instant::now() + timeout;
            let mut dirs = HashSet::new();
            loop {
                let left = end.saturating_duration_since(Instant::now());
                let mut p = libc::pollfd {
                    fd: self.fd.as_raw_fd(),
                    events: libc::POLLIN,
                    revents: 0,
                };
                // SAFETY: one initialized descriptor. The read stays in bounds.
                let n = unsafe {
                    libc::poll(&mut p, 1, left.as_millis() as i32);
                    libc::read(
                        self.fd.as_raw_fd(),
                        self.buffer.as_mut_ptr().cast(),
                        self.buffer.len() * 4,
                    )
                };
                if n <= 0 {
                    break;
                }
                let mut at = 0;
                while at + 16 <= n as usize {
                    // SAFETY: the kernel returns whole, aligned events.
                    let (event, name) = unsafe {
                        let p = self.buffer.as_ptr().cast::<u8>().add(at);
                        let e = &*p.cast::<libc::inotify_event>();
                        (e, std::slice::from_raw_parts(p.add(16), e.len as usize))
                    };
                    at += 16 + event.len as usize;
                    if event.mask & libc::IN_Q_OVERFLOW != 0 {
                        self.lost = true;
                        continue;
                    }
                    if event.mask & libc::IN_IGNORED != 0 {
                        self.paths.remove(&event.wd);
                        continue;
                    }
                    let Some(dir) = self.paths.get(&event.wd).cloned() else {
                        continue;
                    };
                    if event.mask & libc::IN_ISDIR != 0
                        && event.mask & (libc::IN_CREATE | libc::IN_MOVED_TO) != 0
                    {
                        let end = name.iter().position(|&b| b == 0).unwrap_or(name.len());
                        let child = dir.join(&*String::from_utf8_lossy(&name[..end]));
                        self.add_tree(child, &mut dirs);
                    }
                    dirs.insert(dir);
                }
            }
            if std::mem::take(&mut self.lost) {
                out.push(Signal::Rescan);
            } else {
                out.extend(dirs.into_iter().map(Signal::Path));
            }
            Ok(())
        }
        fn position(&self) -> Option<Position> {
            None
        }
    }
    impl Inotify {
        /// Files may be created before the new watch exists. Reporting every
        /// added directory makes the engine list it again.
        fn add_tree(&mut self, root: PathBuf, dirs: &mut HashSet<PathBuf>) {
            let mut stack = vec![root];
            while let Some(dir) = stack.pop() {
                match self.add(dir.clone()) {
                    Ok(()) => {}
                    Err(e) => {
                        self.lost |= e.raw_os_error() == Some(libc::ENOSPC);
                        continue;
                    }
                }
                if let Ok(children) = fs::read_dir(&dir) {
                    stack.extend(
                        children
                            .flatten()
                            .filter(|c| c.file_type().is_ok_and(|t| t.is_dir()))
                            .map(|c| c.path()),
                    );
                }
                dirs.insert(dir);
            }
        }
    }
}
pub fn watch(
    _root: &Path,
    since: Option<Position>,
    _directories: &mut dyn Iterator<Item = PathBuf>,
) -> io::Result<Box<dyn Changes>> {
    if since.is_some() {
        return Err(io::ErrorKind::Unsupported.into());
    }
    #[cfg(target_os = "linux")]
    return Ok(Box::new(inotify::Inotify::new(_directories)?));
    #[cfg(not(target_os = "linux"))]
    Err(io::ErrorKind::Unsupported.into())
}

pub fn conditions() -> Conditions {
    let mut c = Conditions::default();
    let info = fs::read_to_string("/proc/meminfo").unwrap_or_default();
    let field = |name: &str| {
        info.lines()
            .find_map(|l| l.strip_prefix(name))
            .and_then(|l| l.split_whitespace().next()?.parse::<u64>().ok())
            .unwrap_or(0)
            * 1024
    };
    c.memory_total = field("MemTotal:");
    c.memory_available = field("MemAvailable:");
    if let Ok(supplies) = fs::read_dir("/sys/class/power_supply") {
        let mut mains = None;
        let mut discharging = false;
        for s in supplies.flatten() {
            let read = |f: &str| fs::read_to_string(s.path().join(f)).map(|s| s.trim().to_owned());
            if let Ok(online) = read("online") {
                mains = Some(mains.unwrap_or(false) | (online == "1"));
            }
            discharging |= read("status").is_ok_and(|s| s == "Discharging");
        }
        c.on_battery = discharging && mains != Some(true);
    }
    c
}
pub fn background(enabled: bool) {
    #[cfg(target_os = "linux")]
    // SAFETY: affects only the calling thread. Raising the priority again may
    // be refused, so only the I/O class is restored.
    unsafe {
        let id = libc::syscall(libc::SYS_gettid) as libc::id_t;
        if enabled {
            libc::setpriority(libc::PRIO_PROCESS, id, 10);
        }
        let class: libc::c_long = if enabled { 3 << 13 } else { 0 };
        libc::syscall(libc::SYS_ioprio_set, 1, 0, class);
    }
    #[cfg(not(target_os = "linux"))]
    let _ = enabled;
}
pub fn usage() -> Usage {
    let mut u = Usage::default();
    // SAFETY: plain output structure of the documented type.
    unsafe {
        let mut r: libc::rusage = std::mem::zeroed();
        if libc::getrusage(libc::RUSAGE_SELF, &mut r) == 0 {
            let time = |t: libc::timeval| {
                Duration::from_micros(t.tv_sec as u64 * 1_000_000 + t.tv_usec as u64)
            };
            u.cpu = time(r.ru_utime) + time(r.ru_stime);
            u.peak_resident = r.ru_maxrss as u64 * 1024;
        }
    }
    let field = |file: &str, name: &str| {
        fs::read_to_string(file)
            .ok()
            .and_then(|s| {
                s.lines()
                    .find_map(|l| l.strip_prefix(name))
                    .and_then(|l| l.split_whitespace().next()?.parse::<u64>().ok())
            })
            .unwrap_or(0)
    };
    u.resident = field("/proc/self/status", "VmRSS:") * 1024;
    u.private = field("/proc/self/status", "RssAnon:") * 1024;
    u.read = field("/proc/self/io", "read_bytes:");
    u.written = field("/proc/self/io", "write_bytes:");
    u
}

fn launch(program: &str, arg: &Path) -> io::Result<()> {
    let mut child = Command::new(program)
        .arg(arg)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    std::thread::spawn(move || child.wait());
    Ok(())
}
pub fn reveal(path: &Path) -> io::Result<()> {
    launch("xdg-open", path.parent().unwrap_or(path))
}
pub fn open(path: &Path) -> io::Result<()> {
    fs::symlink_metadata(path)?;
    launch("xdg-open", path)
}
pub fn pick_folder(title: &str) -> Option<PathBuf> {
    let zenity = Command::new("zenity")
        .args(["--file-selection", "--directory", "--title", title])
        .output();
    let output = zenity
        .or_else(|_| {
            Command::new("kdialog")
                .arg("--getexistingdirectory")
                .output()
        })
        .ok()?;
    let path = String::from_utf8(output.stdout).ok()?;
    let path = path.trim_end_matches('\n');
    (output.status.success() && !path.is_empty()).then(|| path.into())
}
pub fn data_dir() -> Option<PathBuf> {
    std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| Some(PathBuf::from(std::env::var_os("HOME")?).join(".local/share")))
        .map(|p| p.join("diskara"))
}
pub fn is_elevated() -> bool {
    // SAFETY: no arguments and no failure mode.
    unsafe { libc::geteuid() == 0 }
}
pub fn prefers_turkish() -> bool {
    ["LC_ALL", "LC_MESSAGES", "LANG"]
        .iter()
        .find_map(|v| std::env::var(v).ok().filter(|v| !v.is_empty()))
        .is_some_and(|v| v.starts_with("tr"))
}
pub fn replace(from: &Path, to: &Path) -> io::Result<()> {
    fs::File::open(from)?.sync_all()?;
    fs::rename(from, to)?;
    if let Some(dir) = to.parent() {
        fs::File::open(dir)?.sync_all()?;
    }
    Ok(())
}
pub fn local_offset(seconds: u32) -> i32 {
    // SAFETY: both pointers refer to live, correctly typed values.
    unsafe {
        let mut out: libc::tm = std::mem::zeroed();
        let t = libc::time_t::from(seconds);
        if libc::localtime_r(&t, &mut out).is_null() {
            return 0;
        }
        out.tm_gmtoff as i32
    }
}
pub fn open_sequential(path: &Path) -> io::Result<fs::File> {
    use std::os::unix::fs::OpenOptionsExt;
    // Do not block on a FIFO that replaced a regular file.
    let file = fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NONBLOCK)
        .open(path)?;
    if !file.metadata()?.is_file() {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    Ok(file)
}
