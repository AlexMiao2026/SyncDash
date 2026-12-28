//! Recursive inotify watches. Directory topology changes replace the watch
//! tree before requesting a full rescan, so a moved subtree cannot carry an
//! old descriptor-to-path mapping into the next incremental pass.

use super::{journal::Publisher, RootCursor};
use crate::foundation::{names, path::RootRelativePath, token};
use std::collections::HashMap;
use std::ffi::CString;
use std::io;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};

struct Tree {
    fd: OwnedFd,
    paths: HashMap<i32, String>,
}

const MASK: u32 = libc::IN_CREATE
    | libc::IN_DELETE
    | libc::IN_CLOSE_WRITE
    | libc::IN_MODIFY
    | libc::IN_MOVED_FROM
    | libc::IN_MOVED_TO
    | libc::IN_ATTRIB
    | libc::IN_MOVE_SELF
    | libc::IN_DELETE_SELF
    | libc::IN_ONLYDIR
    | libc::IN_DONT_FOLLOW;

impl Tree {
    fn arm(root: &Path, output: &Publisher) -> io::Result<Self> {
        let fd = unsafe { libc::inotify_init1(libc::IN_NONBLOCK | libc::IN_CLOEXEC) };
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        let fd = unsafe { OwnedFd::from_raw_fd(fd) };
        let mut paths = HashMap::new();
        let mut stack = vec![String::new()];
        while let Some(rel) = stack.pop() {
            if output.stopped() {
                return Err(io::Error::other("inotify stopped"));
            }
            let path = root.join(&rel);
            let native = CString::new(path.as_os_str().as_bytes())?;
            let wd = unsafe { libc::inotify_add_watch(fd.as_raw_fd(), native.as_ptr(), MASK) };
            if wd < 0 {
                return Err(io::Error::last_os_error());
            }
            if paths.insert(wd, rel.clone()).is_some() {
                return Err(io::Error::other("Overlapping directory watches"));
            }
            // Register the parent first. Mutations during enumeration are queued by the kernel.
            for entry in std::fs::read_dir(&path)? {
                let entry = entry?;
                if !entry.file_type()?.is_dir() {
                    continue;
                }
                let name = entry
                    .file_name()
                    .into_string()
                    .map_err(|_| io::Error::other("Non-UTF-8 directory name"))?;
                let child = if rel.is_empty() {
                    name
                } else {
                    format!("{rel}/{name}")
                };
                let valid = RootRelativePath::try_from(child.as_str()).map_err(io::Error::other)?;
                if !names::is_internal_artifact_path(&valid) {
                    stack.push(child);
                }
            }
        }
        Ok(Self { fd, paths })
    }

    fn next(&self, buffer: &mut [u8]) -> io::Result<Option<(bool, Vec<String>)>> {
        let fd = self.fd.as_raw_fd();
        let mut fds = libc::pollfd {
            fd,
            events: libc::POLLIN,
            revents: 0,
        };
        let ready = unsafe { libc::poll(&mut fds, 1, 200) };
        if ready == 0 {
            return Ok(None);
        }
        if ready < 0 {
            return Err(io::Error::last_os_error());
        }
        let n = unsafe { libc::read(fd, buffer.as_mut_ptr().cast(), buffer.len()) };
        if n <= 0 {
            return Err(io::Error::last_os_error());
        }
        let mut data = &buffer[..n as usize];
        let mut paths = Vec::new();
        let reset = || Ok(Some((true, Vec::new())));
        while !data.is_empty() {
            let header = std::mem::size_of::<libc::inotify_event>();
            if data.len() < header {
                return reset();
            }
            let event = unsafe { data.as_ptr().cast::<libc::inotify_event>().read_unaligned() };
            if event.mask
                & (libc::IN_Q_OVERFLOW
                    | libc::IN_IGNORED
                    | libc::IN_UNMOUNT
                    | libc::IN_MOVE_SELF
                    | libc::IN_DELETE_SELF)
                != 0
            {
                return reset();
            }
            let Some(parent) = self.paths.get(&event.wd) else {
                return reset();
            };
            let end = header + event.len as usize;
            let Some(raw) = data.get(header..end) else {
                return reset();
            };
            let Ok(name) = std::str::from_utf8(raw.split(|b| *b == 0).next().unwrap_or_default())
            else {
                return reset();
            };
            if name.is_empty() {
                return reset();
            }
            let path = if parent.is_empty() {
                name.to_owned()
            } else {
                format!("{parent}/{name}")
            };
            if !RootRelativePath::try_from(path.as_str())
                .is_ok_and(|p| names::is_internal_artifact_path(&p))
                && event.mask & libc::IN_ISDIR != 0
            {
                return reset();
            }
            paths.push(path);
            data = &data[end..];
        }
        Ok(Some((false, paths)))
    }
}

pub(super) fn monitor(
    root: PathBuf,
    _: Option<RootCursor>,
    output: &mut Publisher,
) -> io::Result<()> {
    let root = root.canonicalize()?;
    let mut tree = Tree::arm(&root, output)?;
    let mut cursor = RootCursor {
        journal_uuid: None,
        epoch: format!(
            "inotify:{}",
            token::random_token_128().map_err(|e| io::Error::other(e.to_string()))?
        ),
        event_id: 0,
    };
    output.arm(cursor.clone())?;
    let mut buffer = vec![0u8; 64 * 1024];
    while !output.stopped() {
        let Some((reset, paths)) = tree.next(&mut buffer)? else {
            continue;
        };
        if reset {
            tree = Tree::arm(&root, output)?;
        }
        cursor.event_id = cursor
            .event_id
            .checked_add(1)
            .ok_or_else(|| io::Error::other("inotify cursor exhausted"))?;
        output.publish(cursor.clone(), reset, paths);
    }
    Ok(())
}
