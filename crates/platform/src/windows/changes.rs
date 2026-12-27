//! Change sources. NTFS and ReFS journals resume across restarts and work for
//! standard users through the unprivileged control code. That variant hides
//! file names, so changes are reported per parent directory. Other file
//! systems use directory change notifications, which only cover the lifetime
//! of the process.
use super::*;
use crate::{Changes, Position, Signal};
use std::{collections::HashSet, time::Instant};
use windows_sys::Win32::System::{IO::*, Ioctl::*};

const FSCTL_READ_UNPRIVILEGED_USN_JOURNAL: u32 = 0x0009_03ab;

fn query(h: &OwnedHandle) -> io::Result<USN_JOURNAL_DATA_V0> {
    let mut data = USN_JOURNAL_DATA_V0::default();
    let mut n = 0;
    // SAFETY: the input is empty and the output buffer has its exact size.
    check(unsafe {
        DeviceIoControl(
            raw(h),
            FSCTL_QUERY_USN_JOURNAL,
            null(),
            0,
            (&raw mut data).cast(),
            size_of_val(&data) as u32,
            &mut n,
            null_mut(),
        )
    })?;
    Ok(data)
}
fn open_volume(root: &Path) -> io::Result<OwnedHandle> {
    let s = root.to_string_lossy();
    let mut c = s.chars();
    match (c.next(), c.next(), c.as_str()) {
        (Some(letter), Some(':'), "" | "\\" | "/") if letter.is_ascii_alphabetic() => {
            open_handle(&wide(format!(r"\\.\{letter}:")), FILE_TRAVERSE, 0)
        }
        _ => Err(io::ErrorKind::Unsupported.into()),
    }
}
pub fn journal_position(root: &Path) -> Option<Position> {
    let data = query(&open_volume(root).ok()?).ok()?;
    Some(Position {
        journal: data.UsnJournalID,
        next: data.NextUsn,
    })
}

struct Journal {
    volume: OwnedHandle,
    position: Position,
    buffer: Vec<u64>,
}
impl Journal {
    fn open(root: &Path, since: Option<Position>) -> io::Result<Self> {
        let volume = open_volume(root)?;
        let data = query(&volume)?;
        let position = since.unwrap_or(Position {
            journal: data.UsnJournalID,
            next: data.NextUsn,
        });
        if position.journal != data.UsnJournalID
            || position.next < data.FirstUsn
            || position.next > data.NextUsn
        {
            return Err(io::Error::other("change journal history is incomplete"));
        }
        let mut journal = Self {
            volume,
            position,
            buffer: vec![0; 8192],
        };
        // Verify that this account may read before relying on the journal.
        let resume = journal.position;
        journal.read(&mut HashSet::new())?;
        journal.position = resume;
        Ok(journal)
    }
    /// Returns false at the end of the journal.
    fn read(&mut self, dirs: &mut HashSet<u64>) -> io::Result<bool> {
        let request = READ_USN_JOURNAL_DATA_V0 {
            StartUsn: self.position.next,
            ReasonMask: u32::MAX,
            ReturnOnlyOnClose: 0,
            Timeout: 0,
            BytesToWaitFor: 0,
            UsnJournalID: self.position.journal,
        };
        let size = self.buffer.len() * 8;
        let n = control_raw(
            &self.volume,
            FSCTL_READ_UNPRIVILEGED_USN_JOURNAL,
            (&raw const request).cast(),
            size_of_val(&request),
            self.buffer.as_mut_ptr().cast(),
            size,
        )? as usize;
        if n < 8 {
            return Ok(false);
        }
        self.position.next = self.buffer[0] as i64;
        let mut at = 8;
        while at + size_of::<USN_RECORD_V2>() <= n {
            // SAFETY: records are 8-byte aligned and lie within `n` bytes.
            let record = unsafe {
                &*self
                    .buffer
                    .as_ptr()
                    .cast::<u8>()
                    .add(at)
                    .cast::<USN_RECORD_V2>()
            };
            if record.RecordLength == 0 {
                break;
            }
            if record.MajorVersion == 2 {
                dirs.insert(record.ParentFileReferenceNumber);
            }
            at += record.RecordLength as usize;
        }
        Ok(at > 8)
    }
}
impl Changes for Journal {
    fn poll(&mut self, timeout: Duration, out: &mut Vec<Signal>) -> io::Result<()> {
        // Journal reads are cheap. A fixed delay also coalesces bursts.
        std::thread::sleep(timeout);
        let mut dirs = HashSet::new();
        loop {
            match self.read(&mut dirs) {
                Ok(true) if dirs.len() < 100_000 => {}
                Ok(true) | Ok(false) => break,
                Err(e)
                    if matches!(
                        e.raw_os_error().map(|c| c as u32),
                        Some(
                            ERROR_JOURNAL_DELETE_IN_PROGRESS
                                | ERROR_JOURNAL_NOT_ACTIVE
                                | ERROR_JOURNAL_ENTRY_DELETED
                                | ERROR_INVALID_PARAMETER
                        )
                    ) =>
                {
                    out.push(Signal::Rescan);
                    return Ok(());
                }
                Err(e) => return Err(e),
            }
        }
        out.extend(dirs.into_iter().map(Signal::Directory));
        Ok(())
    }
    fn position(&self) -> Option<Position> {
        Some(self.position)
    }
}

struct Notifications {
    root: PathBuf,
    // Declared before the buffers it writes to: dropping cancels the request.
    request: Request,
}
struct Request {
    dir: OwnedHandle,
    event: OwnedHandle,
    overlapped: Box<OVERLAPPED>,
    buffer: Vec<u32>,
    pending: bool,
}
// SAFETY: the kernel owns the boxed OVERLAPPED and buffer until completion.
// Neither moves with the struct and the raw pointers inside are not aliased.
unsafe impl Send for Request {}
impl Request {
    fn start(&mut self) -> io::Result<()> {
        // SAFETY: buffer and OVERLAPPED are heap allocated and outlive the
        // request because Drop waits for its cancellation.
        check(unsafe {
            ReadDirectoryChangesW(
                raw(&self.dir),
                self.buffer.as_mut_ptr().cast(),
                (self.buffer.len() * 4) as u32,
                1,
                FILE_NOTIFY_CHANGE_FILE_NAME
                    | FILE_NOTIFY_CHANGE_DIR_NAME
                    | FILE_NOTIFY_CHANGE_SIZE
                    | FILE_NOTIFY_CHANGE_LAST_WRITE
                    | FILE_NOTIFY_CHANGE_ATTRIBUTES,
                null_mut(),
                &mut *self.overlapped,
                None,
            )
        })?;
        self.pending = true;
        Ok(())
    }
    fn finish(&mut self, wait: bool) -> io::Result<Option<usize>> {
        let mut n = 0;
        // SAFETY: the request was started with this handle and OVERLAPPED.
        let ok =
            unsafe { GetOverlappedResult(raw(&self.dir), &*self.overlapped, &mut n, wait.into()) };
        if ok == 0 {
            let e = io::Error::last_os_error();
            if e.raw_os_error() == Some(ERROR_IO_INCOMPLETE as i32) {
                return Ok(None);
            }
            self.pending = false;
            if e.raw_os_error() == Some(ERROR_NOTIFY_ENUM_DIR as i32) {
                return Ok(Some(0));
            }
            return Err(e);
        }
        self.pending = false;
        Ok(Some(n as usize))
    }
}
impl Drop for Request {
    fn drop(&mut self) {
        if self.pending {
            // SAFETY: cancels only the request owned by this object.
            unsafe { CancelIoEx(raw(&self.dir), &*self.overlapped) };
            let _ = self.finish(true);
        }
    }
}
impl Notifications {
    fn open(root: &Path) -> io::Result<Self> {
        let dir = open_handle(&verbatim(root), FILE_LIST_DIRECTORY, FILE_FLAG_OVERLAPPED)?;
        // SAFETY: creates an unnamed manual-reset event owned by this object.
        let event = unsafe {
            let h = CreateEventW(null(), 1, 0, null());
            if h.is_null() {
                return Err(io::Error::last_os_error());
            }
            OwnedHandle::from_raw_handle(h)
        };
        let mut overlapped = Box::new(OVERLAPPED::default());
        overlapped.hEvent = raw(&event);
        let mut request = Request {
            dir,
            event,
            overlapped,
            buffer: vec![0; 16 * 1024],
            pending: false,
        };
        request.start()?;
        Ok(Self {
            root: root.to_owned(),
            request,
        })
    }
}
impl Changes for Notifications {
    fn poll(&mut self, timeout: Duration, out: &mut Vec<Signal>) -> io::Result<()> {
        let end = Instant::now() + timeout;
        let mut dirs = HashSet::new();
        let mut lost = false;
        loop {
            let left = end.saturating_duration_since(Instant::now());
            // SAFETY: the event handle is alive for the duration of the call.
            unsafe { WaitForSingleObject(raw(&self.request.event), left.as_millis() as u32) };
            let Some(n) = self.request.finish(false)? else {
                break;
            };
            lost |= n == 0;
            let mut at = 0;
            while at + 12 <= n {
                let word = |i: usize| self.request.buffer[at / 4 + i];
                let (next, length) = (word(0) as usize, word(2) as usize / 2);
                // SAFETY: the record and its name lie within `n` bytes.
                let name = unsafe {
                    std::slice::from_raw_parts(
                        self.request.buffer.as_ptr().cast::<u16>().add(at / 2 + 6),
                        length,
                    )
                };
                let name = PathBuf::from(String::from_utf16_lossy(name));
                dirs.insert(self.root.join(name.parent().unwrap_or(Path::new(""))));
                if next == 0 {
                    break;
                }
                at += next;
            }
            self.request.start()?;
        }
        if lost {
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

pub fn watch(
    root: &Path,
    since: Option<Position>,
    _: &mut dyn Iterator<Item = PathBuf>,
) -> io::Result<Box<dyn Changes>> {
    match Journal::open(root, since) {
        Ok(journal) => Ok(Box::new(journal)),
        // An explicit resume point must not silently lose history.
        Err(e) if since.is_some() => Err(e),
        Err(_) => Ok(Box::new(Notifications::open(root)?)),
    }
}
