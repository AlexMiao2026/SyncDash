//! Reuse one gated SMB session. Declare it before the runtime in `SmbBackend` so teardown can
//! abort its task before the runtime drops.

use super::super::error::{VfsError, VfsErrorKind, VfsResult};
use super::super::spec::EndpointSpec;
use super::super::Vfs;
use super::errors::map_smb_err;
use smb2::client::connection::Connection;
use smb2::{SmbClient, Tree};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

pub struct SmbBackend {
    pub(super) spec: EndpointSpec,
    /// Share name (first segment of the phrase root); the tree is connected to this.
    pub(super) share: String,
    /// Path below the share named by the phrase. Every `rel` is resolved under it.
    pub(super) sub: String,
    pub(super) timeout: Duration,
    /// Drop the session before `rt` because teardown aborts a task on that runtime.
    pub(super) conn: OnceLock<Conn>,
    pub(super) rt: tokio::runtime::Runtime,
    pub(super) connect_gate: Mutex<()>,
    pub(super) server_line: Mutex<Option<String>>,
}

pub(super) struct Conn {
    /// Held only to keep the session and its receiver task alive; every operation runs on a
    /// clone of `conn` instead, because the client's own methods want `&mut self` and would
    /// serialize the backend behind one lock.
    pub(super) _client: SmbClient,
    pub(super) conn: Connection,
    pub(super) tree: Arc<Tree>,
}

impl SmbBackend {
    pub fn new(spec: EndpointSpec) -> VfsResult<SmbBackend> {
        let mut segs = spec.root.splitn(2, '/');
        let share = segs.next().unwrap_or("").to_string();
        if share.is_empty() {
            return Err(VfsError::new(
                VfsErrorKind::Protocol,
                format!(
                    "'{}' names no share — an smb root needs at least smb://host/share",
                    spec.display()
                ),
            ));
        }
        let sub = segs.next().unwrap_or("").trim_matches('/').to_string();
        let timeout = spec.timeout();
        let rt = super::super::backend_runtime("syncdash-smb");
        Ok(SmbBackend {
            spec,
            share,
            sub,
            timeout,
            conn: OnceLock::new(),
            rt,
            connect_gate: Mutex::new(()),
            server_line: Mutex::new(None),
        })
    }

    pub(super) fn conn(&self) -> VfsResult<&Conn> {
        self.conn.get().ok_or_else(|| {
            VfsError::new(
                VfsErrorKind::Transient,
                format!(
                    "'{}' is not connected — connect() must run first",
                    self.spec.display()
                ),
            )
        })
    }

    /// Resolve under the share subdirectory with `/` separators for APIs that run `format_path`.
    pub(super) fn share_rel(&self, rel: &str) -> String {
        match (self.sub.as_str(), rel) {
            ("", r) => r.to_string(),
            (s, "") => s.to_string(),
            (s, r) => format!("{s}/{r}"),
        }
    }

    /// Mirror private `Tree::format_path` for raw calls. Use backslashes, omit the leading
    /// separator and prepend `server\share\` for DFS.
    pub(super) fn wire_path(&self, rel: &str) -> String {
        let p = self.share_rel(rel);
        let normalized = p.replace('/', "\\");
        let normalized = normalized.trim_start_matches('\\');
        let tree = match self.conn.get() {
            Some(c) => &c.tree,
            None => return normalized.to_string(),
        };
        if !tree.is_dfs {
            return normalized.to_string();
        }
        let host = tree.server.split(':').next().unwrap_or(&tree.server);
        if normalized.is_empty() {
            format!("{host}\\{}", tree.share_name)
        } else {
            format!("{host}\\{}\\{normalized}", tree.share_name)
        }
    }

    /// Run one operation under the backend's timeout, translating the crate's own error into a
    /// `VfsError`.
    pub(super) fn block<F, T>(&self, what: &str, fut: F) -> VfsResult<T>
    where
        F: std::future::Future<Output = smb2::Result<T>>,
    {
        self.block_vfs(
            what,
            async move { fut.await.map_err(|e| map_smb_err(what, e)) },
        )
    }

    /// `block` for a step that classifies its own failures (the hand-rolled compounds).
    pub(super) fn block_vfs<F, T>(&self, what: &str, fut: F) -> VfsResult<T>
    where
        F: std::future::Future<Output = VfsResult<T>>,
    {
        super::super::block_with_timeout(
            self.rt.handle(),
            self.timeout,
            what,
            Some(&self.spec.display()),
            fut,
        )
    }

    /// Absence is confirmed by [`super::super::absence::confirm_absent`]; this backend supplies only
    /// its own parent listing.
    pub(super) fn confirm_absent(&self, rel: &str) -> VfsResult<()> {
        super::super::absence::confirm_absent(rel, |parent| {
            self.read_dir(parent).map(|entries| {
                entries
                    .into_iter()
                    .map(|entry| entry.name.as_str().to_owned())
                    .collect()
            })
        })
    }
}
