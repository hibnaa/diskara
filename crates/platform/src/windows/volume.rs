use super::*;
use crate::{Kind, Medium, Volume};
use windows_sys::Win32::System::{Diagnostics::Debug::*, Ioctl::*};

fn text(buffer: &[u16]) -> String {
    let end = buffer.iter().position(|&c| c == 0).unwrap_or(buffer.len());
    String::from_utf16_lossy(&buffer[..end])
}

/// Query without data access, which needs no administrator rights.
fn medium(letter: char) -> Medium {
    let Ok(h) = open_handle(&wide(format!(r"\\.\{letter}:")), 0, 0) else {
        return Medium::Unknown;
    };
    let query = |property| STORAGE_PROPERTY_QUERY {
        PropertyId: property,
        QueryType: PropertyStandardQuery,
        AdditionalParameters: [0],
    };
    let mut seek = DEVICE_SEEK_PENALTY_DESCRIPTOR::default();
    if control(
        &h,
        IOCTL_STORAGE_QUERY_PROPERTY,
        &query(StorageDeviceSeekPenaltyProperty),
        &mut seek,
    )
    .is_err()
    {
        return Medium::Unknown;
    }
    if seek.IncursSeekPenalty {
        return Medium::Rotational;
    }
    #[repr(C, align(8))]
    struct Buffer([u8; 1024]);
    let mut buffer = Buffer([0; 1024]);
    let bus = control(
        &h,
        IOCTL_STORAGE_QUERY_PROPERTY,
        &query(StorageDeviceProperty),
        &mut buffer,
    )
    .map(|_| {
        // SAFETY: the driver filled at least the fixed descriptor header.
        unsafe { (*buffer.0.as_ptr().cast::<STORAGE_DEVICE_DESCRIPTOR>()).BusType }
    });
    // BusTypeNvme
    if bus.is_ok_and(|b| b == 17) {
        Medium::Nvme
    } else {
        Medium::Solid
    }
}

pub fn volumes() -> Vec<Volume> {
    let mut out = Vec::new();
    // SAFETY: fixed buffers are passed with their lengths. The error mode only
    // suppresses "insert disk" dialogs on this thread.
    unsafe {
        let mut old = 0;
        SetThreadErrorMode(SEM_FAILCRITICALERRORS, &mut old);
        let drives = GetLogicalDrives();
        for letter in (0..26u8)
            .filter(|i| drives >> i & 1 == 1)
            .map(|i| (b'A' + i) as char)
        {
            let root = format!(r"{letter}:\");
            let w = wide(&root);
            let kind = match GetDriveTypeW(w.as_ptr()) {
                3 | 6 => Kind::Fixed,
                2 => Kind::Removable,
                4 => Kind::Network,
                _ => continue,
            };
            let (mut label, mut fs) = ([0u16; 261], [0u16; 261]);
            let mut serial = 0;
            if GetVolumeInformationW(
                w.as_ptr(),
                label.as_mut_ptr(),
                261,
                &mut serial,
                null_mut(),
                null_mut(),
                fs.as_mut_ptr(),
                261,
            ) == 0
            {
                continue;
            }
            let (mut free, mut total) = (0, 0);
            GetDiskFreeSpaceExW(w.as_ptr(), &mut free, &mut total, null_mut());
            let (mut sectors, mut bytes, mut a, mut b) = (0, 0, 0, 0);
            GetDiskFreeSpaceW(w.as_ptr(), &mut sectors, &mut bytes, &mut a, &mut b);
            let mut guid = [0u16; 64];
            let key = if GetVolumeNameForVolumeMountPointW(w.as_ptr(), guid.as_mut_ptr(), 64) != 0 {
                text(&guid)
                    .chars()
                    .filter(|c| c.is_ascii_hexdigit() || *c == '-')
                    .collect()
            } else {
                format!("{serial:08x}")
            };
            out.push(Volume {
                key,
                root: root.into(),
                label: text(&label),
                filesystem: text(&fs),
                kind,
                medium: if kind == Kind::Network {
                    Medium::Unknown
                } else {
                    medium(letter)
                },
                total,
                free,
                cluster: (sectors * bytes).max(512),
            });
        }
        SetThreadErrorMode(old, null_mut());
    }
    out
}
