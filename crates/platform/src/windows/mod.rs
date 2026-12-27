//! Win32 adapters. All handles are owned and closed on drop.
use crate::{Conditions, Entry, Usage, flags};
use std::{
    ffi::{OsStr, c_void},
    io,
    os::windows::{ffi::OsStrExt, io::FromRawHandle, io::OwnedHandle},
    path::{Path, PathBuf},
    ptr::{null, null_mut},
    time::Duration,
};
use windows_sys::Win32::{
    Foundation::*,
    Storage::FileSystem::*,
    System::{Power::*, ProcessStatus::*, SystemInformation::*, Threading::*},
};
use windows_sys::core::BOOL;

mod changes;
pub mod elevate;
mod shell;
mod volume;
pub use changes::{journal_position, watch};
pub use elevate::is_elevated;
pub use shell::{open, pick_folder, prefers_turkish, reveal};
pub use volume::volumes;

fn wide(s: impl AsRef<OsStr>) -> Vec<u16> {
    s.as_ref().encode_wide().chain([0]).collect()
}
/// Extended-length form, so that paths beyond MAX_PATH and names ending in a
/// dot or space reach the file system unchanged.
fn verbatim(path: &Path) -> Vec<u16> {
    let s = path.as_os_str();
    let mut out: Vec<u16> = Vec::with_capacity(s.len() + 8);
    let bytes = s.as_encoded_bytes();
    if bytes.starts_with(br"\\?\") || bytes.starts_with(br"\\.\") || !path.is_absolute() {
        out.extend(s.encode_wide());
    } else if bytes.starts_with(br"\\") {
        out.extend(OsStr::new(r"\\?\UNC\").encode_wide());
        out.extend(s.encode_wide().skip(2));
    } else {
        out.extend(OsStr::new(r"\\?\").encode_wide());
        out.extend(s.encode_wide());
    }
    for c in &mut out {
        if *c == u16::from(b'/') {
            *c = u16::from(b'\\')
        }
    }
    out.push(0);
    out
}
fn check(ok: BOOL) -> io::Result<()> {
    if ok == 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}
/// FILETIME ticks to saturating Unix seconds.
fn unix_time(ticks: i64) -> u32 {
    (ticks / 10_000_000 - 11_644_473_600).clamp(0, u32::MAX.into()) as u32
}
/// Name surrogates point at another name. Every other tag (cloud files,
/// deduplication, WOF) still is the file itself.
fn translate(attributes: u32, tag: u32) -> u16 {
    let mut f = 0;
    for (bit, flag) in [
        (FILE_ATTRIBUTE_DIRECTORY, flags::DIR),
        (FILE_ATTRIBUTE_HIDDEN, flags::HIDDEN),
        (FILE_ATTRIBUTE_SYSTEM, flags::SYSTEM),
        (FILE_ATTRIBUTE_SPARSE_FILE, flags::SPARSE),
        (FILE_ATTRIBUTE_COMPRESSED, flags::COMPRESSED),
        (FILE_ATTRIBUTE_OFFLINE, flags::OFFLINE),
        (FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS, flags::OFFLINE),
        (FILE_ATTRIBUTE_RECALL_ON_OPEN, flags::OFFLINE),
    ] {
        if attributes & bit != 0 {
            f |= flag
        }
    }
    if attributes & FILE_ATTRIBUTE_REPARSE_POINT != 0 && tag & 0x2000_0000 != 0 {
        f |= flags::LINK
    }
    f
}

fn open_handle(path: &[u16], access: u32, extra: u32) -> io::Result<OwnedHandle> {
    // SAFETY: `path` is NUL-terminated. The returned handle is owned here.
    unsafe {
        let h = CreateFileW(
            path.as_ptr(),
            access,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            null(),
            OPEN_EXISTING,
            FILE_FLAG_BACKUP_SEMANTICS | extra,
            null_mut(),
        );
        if h == INVALID_HANDLE_VALUE {
            return Err(io::Error::last_os_error());
        }
        Ok(OwnedHandle::from_raw_handle(h))
    }
}
fn raw(h: &OwnedHandle) -> HANDLE {
    use std::os::windows::io::AsRawHandle;
    h.as_raw_handle()
}

const LIST_BUFFER: usize = 64 * 1024;
pub fn list(dir: &Path, out: &mut Vec<Entry>) -> io::Result<()> {
    thread_local! {
        static BUFFER: std::cell::RefCell<Vec<u64>> = const { std::cell::RefCell::new(Vec::new()) };
    }
    let h = open_handle(
        &verbatim(dir),
        FILE_LIST_DIRECTORY,
        FILE_FLAG_OPEN_REPARSE_POINT,
    )?;
    BUFFER.with_borrow_mut(|buffer| {
        buffer.resize(LIST_BUFFER / 8, 0);
        loop {
            // SAFETY: the buffer is 8-byte aligned and its size is passed.
            let ok = unsafe {
                GetFileInformationByHandleEx(
                    raw(&h),
                    FileIdBothDirectoryInfo,
                    buffer.as_mut_ptr().cast(),
                    LIST_BUFFER as u32,
                )
            };
            if ok == 0 {
                let e = io::Error::last_os_error();
                return match e.raw_os_error().map(|c| c as u32) {
                    Some(ERROR_NO_MORE_FILES | ERROR_FILE_NOT_FOUND) => Ok(()),
                    _ => Err(e),
                };
            }
            let mut at = 0usize;
            loop {
                // SAFETY: the kernel filled a chain of aligned records that
                // stays within the buffer. Name length is in bytes.
                let (info, name) = unsafe {
                    let p = buffer.as_ptr().cast::<u8>().add(at);
                    let info = &*p.cast::<FILE_ID_BOTH_DIR_INFO>();
                    let name = std::slice::from_raw_parts(
                        p.add(std::mem::offset_of!(FILE_ID_BOTH_DIR_INFO, FileName))
                            .cast::<u16>(),
                        info.FileNameLength as usize / 2,
                    );
                    (info, name)
                };
                if !matches!(name, [46] | [46, 46]) {
                    out.push(Entry {
                        name: String::from_utf16_lossy(name),
                        id: info.FileId as u64,
                        size: info.EndOfFile as u64,
                        allocated: info.AllocationSize as u64,
                        created: unix_time(info.CreationTime),
                        modified: unix_time(info.LastWriteTime),
                        // EaSize carries the tag for reparse points.
                        flags: translate(info.FileAttributes, info.EaSize),
                    });
                }
                if info.NextEntryOffset == 0 {
                    break;
                }
                at += info.NextEntryOffset as usize;
            }
        }
    })
}

pub fn stat(path: &Path) -> io::Result<Entry> {
    let h = open_handle(
        &verbatim(path),
        FILE_READ_ATTRIBUTES,
        FILE_FLAG_OPEN_REPARSE_POINT,
    )?;
    // SAFETY: each structure is plain data passed with its own size.
    unsafe {
        let mut info: BY_HANDLE_FILE_INFORMATION = std::mem::zeroed();
        check(GetFileInformationByHandle(raw(&h), &mut info))?;
        let mut standard: FILE_STANDARD_INFO = std::mem::zeroed();
        check(GetFileInformationByHandleEx(
            raw(&h),
            FileStandardInfo,
            (&raw mut standard).cast(),
            size_of::<FILE_STANDARD_INFO>() as u32,
        ))?;
        let mut tag: FILE_ATTRIBUTE_TAG_INFO = std::mem::zeroed();
        GetFileInformationByHandleEx(
            raw(&h),
            FileAttributeTagInfo,
            (&raw mut tag).cast(),
            size_of::<FILE_ATTRIBUTE_TAG_INFO>() as u32,
        );
        let ticks =
            |t: FILETIME| (u64::from(t.dwHighDateTime) << 32 | u64::from(t.dwLowDateTime)) as i64;
        Ok(Entry {
            name: path
                .file_name()
                .unwrap_or(path.as_os_str())
                .to_string_lossy()
                .into_owned(),
            id: u64::from(info.nFileIndexHigh) << 32 | u64::from(info.nFileIndexLow),
            size: standard.EndOfFile as u64,
            allocated: standard.AllocationSize as u64,
            created: unix_time(ticks(info.ftCreationTime)),
            modified: unix_time(ticks(info.ftLastWriteTime)),
            flags: translate(info.dwFileAttributes, tag.ReparseTag),
        })
    }
}

pub fn conditions() -> Conditions {
    let mut c = Conditions::default();
    // SAFETY: out-parameters are plain data with their documented sizes.
    unsafe {
        let mut power: SYSTEM_POWER_STATUS = std::mem::zeroed();
        if GetSystemPowerStatus(&mut power) != 0 {
            c.on_battery = power.ACLineStatus == 0;
            c.battery_saver = power.SystemStatusFlag == 1;
        }
        let mut memory: MEMORYSTATUSEX = std::mem::zeroed();
        memory.dwLength = size_of::<MEMORYSTATUSEX>() as u32;
        if GlobalMemoryStatusEx(&mut memory) != 0 {
            c.memory_total = memory.ullTotalPhys;
            c.memory_available = memory.ullAvailPhys;
        }
    }
    c
}
pub fn background(enabled: bool) {
    // SAFETY: only affects the calling thread. Repeating a mode fails harmlessly.
    unsafe {
        SetThreadPriority(
            GetCurrentThread(),
            if enabled {
                THREAD_MODE_BACKGROUND_BEGIN
            } else {
                THREAD_MODE_BACKGROUND_END
            },
        );
    }
}
pub fn usage() -> Usage {
    let mut u = Usage::default();
    // SAFETY: pseudo handle of this process and correctly sized out-parameters.
    unsafe {
        let p = GetCurrentProcess();
        let mut t: [FILETIME; 4] = std::mem::zeroed();
        let [a, b, kernel, user] = &mut t;
        if GetProcessTimes(p, a, b, kernel, user) != 0 {
            let ticks =
                |t: &FILETIME| u64::from(t.dwHighDateTime) << 32 | u64::from(t.dwLowDateTime);
            u.cpu = Duration::from_nanos((ticks(kernel) + ticks(user)) * 100);
        }
        let mut m: PROCESS_MEMORY_COUNTERS_EX = std::mem::zeroed();
        let size = size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32;
        m.cb = size;
        if K32GetProcessMemoryInfo(p, (&raw mut m).cast(), size) != 0 {
            u.resident = m.WorkingSetSize as u64;
            u.peak_resident = m.PeakWorkingSetSize as u64;
            u.private = m.PrivateUsage as u64;
        }
        let mut io: IO_COUNTERS = std::mem::zeroed();
        if GetProcessIoCounters(p, &mut io) != 0 {
            u.read = io.ReadTransferCount;
            u.written = io.WriteTransferCount;
        }
    }
    u
}

pub fn data_dir() -> Option<PathBuf> {
    std::env::var_os("LOCALAPPDATA").map(|p| PathBuf::from(p).join("Diskara"))
}
pub fn replace(from: &Path, to: &Path) -> io::Result<()> {
    std::fs::OpenOptions::new()
        .write(true)
        .open(from)?
        .sync_all()?;
    // SAFETY: both strings are NUL-terminated.
    check(unsafe {
        MoveFileExW(
            verbatim(from).as_ptr(),
            verbatim(to).as_ptr(),
            MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
        )
    })
}

fn control<I, O>(h: &OwnedHandle, code: u32, input: &I, output: &mut O) -> io::Result<u32> {
    control_raw(
        h,
        code,
        (input as *const I).cast(),
        size_of::<I>(),
        (output as *mut O).cast(),
        size_of::<O>(),
    )
}
fn control_raw(
    h: &OwnedHandle,
    code: u32,
    input: *const c_void,
    input_size: usize,
    output: *mut c_void,
    output_size: usize,
) -> io::Result<u32> {
    let mut n = 0;
    // SAFETY: callers pass live buffers together with their exact sizes.
    check(unsafe {
        windows_sys::Win32::System::IO::DeviceIoControl(
            h.as_raw(),
            code,
            input,
            input_size as u32,
            output,
            output_size as u32,
            &mut n,
            null_mut(),
        )
    })?;
    Ok(n)
}
trait Raw {
    fn as_raw(&self) -> HANDLE;
}
impl Raw for OwnedHandle {
    fn as_raw(&self) -> HANDLE {
        raw(self)
    }
}

pub fn local_offset(seconds: u32) -> i32 {
    use windows_sys::Win32::System::Time::*;
    let ticks = (i64::from(seconds) + 11_644_473_600) * 10_000_000;
    let split = |t: i64| FILETIME {
        dwLowDateTime: t as u32,
        dwHighDateTime: (t >> 32) as u32,
    };
    // SAFETY: all structures are plain data owned by this frame.
    unsafe {
        let (mut utc, mut local) = (SYSTEMTIME::default(), SYSTEMTIME::default());
        let mut back = FILETIME::default();
        if FileTimeToSystemTime(&split(ticks), &mut utc) == 0
            || SystemTimeToTzSpecificLocalTime(null(), &utc, &mut local) == 0
            || SystemTimeToFileTime(&local, &mut back) == 0
        {
            return 0;
        }
        let shifted = i64::from(back.dwHighDateTime) << 32 | i64::from(back.dwLowDateTime);
        ((shifted - ticks) / 10_000_000) as i32
    }
}

pub fn open_sequential(path: &Path) -> io::Result<std::fs::File> {
    let h = open_handle(
        &verbatim(path),
        GENERIC_READ,
        FILE_FLAG_SEQUENTIAL_SCAN | FILE_FLAG_OPEN_NO_RECALL,
    )?;
    Ok(h.into())
}
