use super::*;
use std::{ffi::OsString, os::windows::ffi::OsStringExt};
use windows_sys::{
    Win32::{
        Foundation::{HWND, LPARAM},
        System::{
            Com::{CLSCTX_INPROC_SERVER, CoCreateInstance, CoTaskMemFree},
            Ole::*,
            Threading::GetCurrentProcessId,
        },
        UI::{Shell::*, WindowsAndMessaging::*},
    },
    core::{BOOL, GUID},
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
type This = *mut c_void;
/// Start of the IFileDialog method table. windows-sys has no COM interfaces.
#[repr(C)]
struct DialogMethods {
    query: usize,
    retain: usize,
    release: unsafe extern "system" fn(This) -> u32,
    show: unsafe extern "system" fn(This, HWND) -> i32,
    file_types: [usize; 5],
    set_options: unsafe extern "system" fn(This, u32) -> i32,
    get_options: unsafe extern "system" fn(This, *mut u32) -> i32,
    folders_and_names: [usize; 6],
    set_title: unsafe extern "system" fn(This, *const u16) -> i32,
    labels: [usize; 2],
    result: unsafe extern "system" fn(This, *mut This) -> i32,
}
/// Start of the IShellItem method table.
#[repr(C)]
struct ItemMethods {
    query: usize,
    retain: usize,
    release: unsafe extern "system" fn(This) -> u32,
    bind_and_parent: [usize; 2],
    name: unsafe extern "system" fn(This, i32, *mut *mut u16) -> i32,
}
const IFILE_OPEN_DIALOG: GUID = GUID::from_u128(0xd57c7288_d4ad_4768_be02_9d969532d960);

/// The visible titled window of this process, which a dialog must stay above.
fn main_window() -> HWND {
    unsafe extern "system" fn check(window: HWND, found: LPARAM) -> BOOL {
        // SAFETY: `found` points to the live variable of the caller.
        unsafe {
            let mut process = 0;
            GetWindowThreadProcessId(window, &mut process);
            let ours = process == GetCurrentProcessId()
                && IsWindowVisible(window) != 0
                && GetWindow(window, GW_OWNER).is_null()
                && GetWindowTextLengthW(window) > 0;
            if ours {
                *(found as *mut HWND) = window;
            }
            BOOL::from(!ours)
        }
    }
    let mut found: HWND = null_mut();
    // SAFETY: the callback only runs during the call.
    unsafe { EnumWindows(Some(check), &raw mut found as LPARAM) };
    found
}
pub fn pick_folder(title: &str) -> Option<PathBuf> {
    let title = wide(title);
    with_ole(move || {
        let mut dialog: This = null_mut();
        // SAFETY: the method tables match the documented interfaces. Both
        // objects are released once and the name is freed after copying.
        unsafe {
            if CoCreateInstance(
                &FileOpenDialog,
                null_mut(),
                CLSCTX_INPROC_SERVER,
                &IFILE_OPEN_DIALOG,
                &mut dialog,
            ) < 0
            {
                return None;
            }
            let d = &**dialog.cast::<*const DialogMethods>();
            let mut options = 0;
            (d.get_options)(dialog, &mut options);
            (d.set_options)(dialog, options | FOS_PICKFOLDERS | FOS_FORCEFILESYSTEM);
            (d.set_title)(dialog, title.as_ptr());
            let mut item: This = null_mut();
            let mut path = None;
            if (d.show)(dialog, main_window()) >= 0 && (d.result)(dialog, &mut item) >= 0 {
                let i = &**item.cast::<*const ItemMethods>();
                let mut name = null_mut();
                if (i.name)(item, SIGDN_FILESYSPATH, &mut name) >= 0 {
                    let n = (0..).take_while(|&n| *name.add(n) != 0).count();
                    let text = std::slice::from_raw_parts(name, n);
                    path = Some(PathBuf::from(OsString::from_wide(text)));
                    CoTaskMemFree(name.cast());
                }
                (i.release)(item);
            }
            (d.release)(dialog);
            path
        }
    })
    .ok()?
}
pub fn prefers_turkish() -> bool {
    // SAFETY: no arguments. The low ten bits are the primary language.
    unsafe { GetUserDefaultUILanguage() & 0x3ff == 0x1f }
}
