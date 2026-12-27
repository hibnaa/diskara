//! Optional one-shot administrator helper.
//!
//! Only reading the raw file table needs elevation. The helper receives a
//! drive letter and a pipe name, sends records and exits. It never writes to
//! the file system, and the user interface stays unprivileged.
use super::*;
use std::{fs::File, io::Read, os::windows::fs::FileExt, time::Instant};
use windows_sys::Win32::{
    Security::*,
    System::Pipes::*,
    UI::{Shell::*, WindowsAndMessaging::SW_HIDE},
};

pub const HELPER: &str = "--read-file-table";
const PIPE: &str = r"\\.\pipe\diskara-";

pub fn is_elevated() -> bool {
    // SAFETY: the token is owned and the output has its documented size.
    unsafe {
        let mut token = null_mut();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0 {
            return false;
        }
        let token = OwnedHandle::from_raw_handle(token);
        let mut value = TOKEN_ELEVATION::default();
        let mut n = 0;
        GetTokenInformation(
            raw(&token),
            TokenElevation,
            (&raw mut value).cast(),
            size_of_val(&value) as u32,
            &mut n,
        ) != 0
            && value.TokenIsElevated != 0
    }
}

/// Sector-aligned access to a live volume.
pub struct Raw(File);
impl Raw {
    pub fn open(letter: char) -> io::Result<Self> {
        if !letter.is_ascii_alphabetic() {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let h = open_handle(&wide(format!(r"\\.\{letter}:")), GENERIC_READ, 0)?;
        Ok(Self(File::from(h)))
    }
}
impl crate::mft::ReadAt for Raw {
    fn read_at(&mut self, mut offset: u64, mut buffer: &mut [u8]) -> io::Result<()> {
        while !buffer.is_empty() {
            let n = self.0.seek_read(buffer, offset)?;
            if n == 0 {
                return Err(io::ErrorKind::UnexpectedEof.into());
            }
            offset += n as u64;
            buffer = &mut buffer[n..];
        }
        Ok(())
    }
}

/// Entry point of the elevated process.
pub fn helper(args: &[String]) -> io::Result<()> {
    let [letter, token] = args else {
        return Err(io::ErrorKind::InvalidInput.into());
    };
    let mut letters = letter.chars();
    let (Some(letter), None) = (letters.next(), letters.next()) else {
        return Err(io::ErrorKind::InvalidInput.into());
    };
    if token.len() != 32 || !token.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    // Identification level: the pipe owner cannot act with our token.
    let pipe = open_handle(
        &wide(format!("{PIPE}{token}")),
        GENERIC_WRITE,
        SECURITY_SQOS_PRESENT | SECURITY_IDENTIFICATION,
    )?;
    let mut out = io::BufWriter::with_capacity(256 * 1024, File::from(pipe));
    let mut volume = Raw::open(letter)?;
    crate::mft::read(&mut volume, &mut |node| crate::mft::encode(&mut out, node))?;
    crate::mft::finish(&mut out)
}

/// Ask for consent, start the helper and return its record stream.
pub fn read_file_table(letter: char) -> io::Result<impl Read> {
    use std::hash::{BuildHasher, RandomState};
    let random = || RandomState::new().hash_one(std::process::id());
    let token = format!("{:016x}{:016x}", random(), random());
    // SAFETY: all strings outlive their calls, handles become owned at once.
    unsafe {
        let h = CreateNamedPipeW(
            wide(format!("{PIPE}{token}")).as_ptr(),
            PIPE_ACCESS_INBOUND | FILE_FLAG_FIRST_PIPE_INSTANCE,
            PIPE_TYPE_BYTE | PIPE_NOWAIT | PIPE_REJECT_REMOTE_CLIENTS,
            1,
            0,
            1024 * 1024,
            0,
            null(),
        );
        if h == INVALID_HANDLE_VALUE {
            return Err(io::Error::last_os_error());
        }
        let pipe = OwnedHandle::from_raw_handle(h);
        let exe = wide(std::env::current_exe()?);
        let args = wide(format!("{HELPER} {letter} {token}"));
        let verb = wide("runas");
        let mut info: SHELLEXECUTEINFOW = std::mem::zeroed();
        info.cbSize = size_of::<SHELLEXECUTEINFOW>() as u32;
        info.fMask = SEE_MASK_NOCLOSEPROCESS | SEE_MASK_NOASYNC;
        info.lpVerb = verb.as_ptr();
        info.lpFile = exe.as_ptr();
        info.lpParameters = args.as_ptr();
        info.nShow = SW_HIDE;
        check(ShellExecuteExW(&mut info))?;
        let process = OwnedHandle::from_raw_handle(info.hProcess);
        let start = Instant::now();
        loop {
            ConnectNamedPipe(raw(&pipe), null_mut());
            match GetLastError() {
                ERROR_PIPE_CONNECTED | ERROR_NO_DATA => break,
                _ => {}
            }
            if WaitForSingleObject(raw(&process), 20) == WAIT_OBJECT_0 {
                return Err(io::Error::other("the administrator helper stopped early"));
            }
            if start.elapsed() > Duration::from_secs(30) {
                return Err(io::ErrorKind::TimedOut.into());
            }
        }
        let mut client = 0;
        check(GetNamedPipeClientProcessId(raw(&pipe), &mut client))?;
        if client != GetProcessId(raw(&process)) {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        let mode = PIPE_READMODE_BYTE | PIPE_WAIT;
        check(SetNamedPipeHandleState(raw(&pipe), &mode, null(), null()))?;
        Ok(io::BufReader::with_capacity(256 * 1024, File::from(pipe)))
    }
}
