//! ReadDirectoryChangesW supplies root-scoped paths. On volumes where the
//! login can query NTFS, track the USN journal generation and readable range
//! as an independent continuity check. No elevation or journal creation.

use super::{journal::Publisher, notifications, RootCursor};
use std::fs::{File, OpenOptions};
use std::io;
use std::os::windows::{
    fs::OpenOptionsExt,
    io::{AsRawHandle, FromRawHandle, OwnedHandle},
};
use std::path::{Component, Path, PathBuf, Prefix};
use std::ptr::{null, null_mut};
use windows_sys::Win32::{
    Foundation::{ERROR_IO_PENDING, WAIT_OBJECT_0, WAIT_TIMEOUT},
    Storage::FileSystem::*,
    System::{
        Ioctl::{FSCTL_QUERY_USN_JOURNAL, USN_JOURNAL_DATA_V0, USN_JOURNAL_DATA_V2},
        Threading::{CreateEventW, WaitForSingleObject},
        IO::{CancelIoEx, DeviceIoControl, GetOverlappedResult, OVERLAPPED},
    },
};

fn volume(root: &Path) -> Option<File> {
    let Component::Prefix(prefix) = root.components().next()? else {
        return None;
    };
    let (Prefix::Disk(letter) | Prefix::VerbatimDisk(letter)) = prefix.kind() else {
        return None;
    };
    OpenOptions::new()
        .access_mode(0)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE)
        .open(format!(r"\\.\{}:", letter as char))
        .ok()
}

fn usn(volume: &File) -> Option<(RootCursor, u64)> {
    // Newer volumes can return a longer structure. Only read the V0 prefix.
    let mut data = USN_JOURNAL_DATA_V2::default();
    let mut count = 0;
    let size = std::mem::size_of_val(&data) as u32;
    let result = unsafe {
        DeviceIoControl(
            volume.as_raw_handle(),
            FSCTL_QUERY_USN_JOURNAL,
            null(),
            0,
            std::ptr::from_mut(&mut data).cast(),
            size,
            &mut count,
            null_mut(),
        )
    };
    if result == 0
        || count < std::mem::size_of::<USN_JOURNAL_DATA_V0>() as u32
        || data.NextUsn < data.FirstUsn
    {
        return None;
    }
    let id = format!("usn:{:016x}", data.UsnJournalID);
    Some((
        RootCursor {
            journal_uuid: Some(id.clone()),
            epoch: id,
            event_id: data.NextUsn.try_into().ok()?,
        },
        data.FirstUsn.max(data.LowestValidUsn).try_into().ok()?,
    ))
}

pub(super) fn monitor(
    root: PathBuf,
    resume: Option<RootCursor>,
    output: &mut Publisher,
) -> io::Result<()> {
    let root = root.canonicalize()?;
    let directory = OpenOptions::new()
        .access_mode(FILE_LIST_DIRECTORY)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OVERLAPPED)
        .open(&root)?;
    let volume = volume(&root);
    let volatile = RootCursor {
        journal_uuid: None,
        epoch: format!(
            "rdcw:{}",
            crate::foundation::token::random_token_128()
                .map_err(|e| io::Error::other(e.to_string()))?
        ),
        event_id: 0,
    };
    let mut cursor = volume
        .as_ref()
        .and_then(usn)
        .map_or_else(|| volatile.clone(), |v| v.0);
    let mut buffer = vec![0u32; 16 * 1024];
    let handle = directory.as_raw_handle();
    let mask = FILE_NOTIFY_CHANGE_FILE_NAME
        | FILE_NOTIFY_CHANGE_DIR_NAME
        | FILE_NOTIFY_CHANGE_SIZE
        | FILE_NOTIFY_CHANGE_ATTRIBUTES
        | FILE_NOTIFY_CHANGE_LAST_WRITE
        | FILE_NOTIFY_CHANGE_SECURITY;
    let mut first = true;
    while !output.stopped() {
        let event = unsafe { CreateEventW(null(), 1, 0, null()) };
        if event.is_null() {
            return Err(io::Error::last_os_error());
        }
        let event = unsafe { OwnedHandle::from_raw_handle(event) };
        let mut request = OVERLAPPED {
            hEvent: event.as_raw_handle(),
            ..Default::default()
        };
        let queued = unsafe {
            ReadDirectoryChangesW(
                handle,
                buffer.as_mut_ptr().cast(),
                (buffer.len() * 4) as u32,
                1,
                mask,
                null_mut(),
                &mut request,
                None,
            )
        };
        if queued == 0 && io::Error::last_os_error().raw_os_error() != Some(ERROR_IO_PENDING as i32)
        {
            return Err(io::Error::last_os_error());
        }
        // The OS owns buffer and request through completion, including when
        // arming or waiting fails. Cancel and drain before returning.
        let armed = if first {
            output.arm(cursor.clone())
        } else {
            Ok(())
        };
        let mut bytes = 0;
        loop {
            let wait = unsafe { WaitForSingleObject(event.as_raw_handle(), 200) };
            if wait == WAIT_OBJECT_0 {
                break;
            }
            if wait != WAIT_TIMEOUT || output.stopped() || armed.is_err() {
                unsafe {
                    CancelIoEx(handle, &request);
                    GetOverlappedResult(handle, &request, &mut bytes, 1);
                }
                if wait != WAIT_TIMEOUT {
                    return Err(io::Error::other("Directory watch failed"));
                }
                return armed;
            }
        }
        armed?;
        if unsafe { GetOverlappedResult(handle, &request, &mut bytes, 0) } == 0 {
            return Err(io::Error::last_os_error());
        }
        let mut reset = false;
        if let Some((now, first_usn)) = volume.as_ref().and_then(usn) {
            let gap = |old: &RootCursor| {
                old.epoch != now.epoch || old.event_id < first_usn || old.event_id > now.event_id
            };
            reset = gap(&cursor) || (first && resume.as_ref().is_some_and(gap));
            cursor = now;
        } else {
            if cursor.journal_uuid.is_some() {
                reset = true;
                cursor = volatile.clone();
            }
            cursor.event_id = cursor
                .event_id
                .checked_add(1)
                .ok_or_else(|| io::Error::other("Directory cursor exhausted"))?;
        }
        first = false;
        if bytes as usize > buffer.len() * 4 {
            return Err(io::Error::other("Invalid directory notification size"));
        }
        let data =
            unsafe { std::slice::from_raw_parts(buffer.as_ptr().cast::<u8>(), bytes as usize) };
        let paths = notifications::decode(data);
        output.publish(
            cursor.clone(),
            reset || paths.is_none(),
            paths.unwrap_or_default(),
        );
    }
    Ok(())
}
