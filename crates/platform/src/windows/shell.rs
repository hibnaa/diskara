use super::*;
use windows_sys::Win32::{
    System::{Com::CoTaskMemFree, Ole::*},
    UI::{Shell::*, WindowsAndMessaging::SW_SHOWNORMAL},
};
#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetUserDefaultUILanguage() -> u16;
}

/// The shell needs a COM apartment, so run each request on its own thread.
fn with_ole<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> io::Result<T> {
    std::thread::Builder::new()
        .name("shell".into())
        .spawn(move || {
            // SAFETY: balanced on the same thread when initialization succeeds.
            let ready = unsafe { OleInitialize(null()) } >= 0;
            let value = f();
            if ready {
                unsafe { OleUninitialize() }
            }
            value
        })?
        .join()
        .map_err(|_| io::Error::other("shell request failed"))
}
pub fn reveal(path: &Path) -> io::Result<()> {
    let path = path.to_owned();
    with_ole(move || {
        // SAFETY: the item list is freed exactly once.
        unsafe {
            let item = ILCreateFromPathW(wide(&path).as_ptr());
            if item.is_null() {
                return Err(io::Error::from(io::ErrorKind::NotFound));
            }
            let hr = SHOpenFolderAndSelectItems(item, 0, null(), 0);
            ILFree(item);
            if hr < 0 {
                Err(io::Error::from_raw_os_error(hr))
            } else {
                Ok(())
            }
        }
    })?
}
pub fn open(path: &Path) -> io::Result<()> {
    if !path.exists() {
        return Err(io::ErrorKind::NotFound.into());
    }
    let path = path.to_owned();
    with_ole(move || {
        // SAFETY: strings are NUL-terminated and live across the call.
        let code = unsafe {
            ShellExecuteW(
                null_mut(),
                wide("open").as_ptr(),
                wide(&path).as_ptr(),
                null(),
                null(),
                SW_SHOWNORMAL,
            )
        } as usize;
        if code <= 32 {
            Err(io::Error::from_raw_os_error(code as i32))
        } else {
            Ok(())
        }
    })?
}
pub fn pick_folder(title: &str) -> Option<PathBuf> {
    let title = wide(title);
    with_ole(move || {
        // SAFETY: zero is valid for the optional members. The returned item
        // list is freed after its path has been copied.
        unsafe {
            let mut info: BROWSEINFOW = std::mem::zeroed();
            info.lpszTitle = title.as_ptr();
            info.ulFlags = BIF_RETURNONLYFSDIRS | BIF_NEWDIALOGSTYLE;
            let item = SHBrowseForFolderW(&info);
            if item.is_null() {
                return None;
            }
            let mut buffer = vec![0u16; 32768];
            let ok = SHGetPathFromIDListEx(item, buffer.as_mut_ptr(), buffer.len() as u32, 0);
            CoTaskMemFree(item.cast());
            let end = buffer.iter().position(|&c| c == 0)?;
            (ok != 0 && end > 0).then(|| PathBuf::from(String::from_utf16_lossy(&buffer[..end])))
        }
    })
    .ok()?
}
pub fn prefers_turkish() -> bool {
    // SAFETY: no arguments. The low ten bits are the primary language.
    unsafe { GetUserDefaultUILanguage() & 0x3ff == 0x1f }
}
