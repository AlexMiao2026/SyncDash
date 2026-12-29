//! Per-file receipts live outside the synchronized trees. Root identities and
//! ledger IDs select a slot. A receipt cannot grant permission to execute a plan.

use std::io::{self, Read, Write};

use crate::foundation::path::RootRelativePath;
use crate::fs::local_root::LocalRoot;
use crate::fs::vfs::{PartialStage, VMeta, Vfs};
use crate::model::plan::Op;

use super::super::schedule::Shared;

#[cfg(test)]
mod tests;

use crate::pipeline::apply::recovery::{slot_key, Description, Record, MAX_RECEIPT};
const CHECKPOINT_INTERVAL: u64 = 4 * 1024 * 1024;

pub(super) struct Slot {
    root: LocalRoot,
    name: RootRelativePath,
    key: [u8; 32],
    binding: [u8; 32],
    description: Option<Description>,
}

pub(in crate::pipeline::apply::execute) struct Checkpoint {
    slot: Slot,
    pub(super) record: Record,
    handle: std::fs::File,
}

fn fingerprint(meta: &VMeta) -> (u64, i64, Option<u32>, Option<&str>) {
    (meta.size, meta.mtime_ms, meta.mode, meta.file_id.as_deref())
}

fn invalid() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        "invalid SSH transfer checkpoint",
    )
}

impl Slot {
    pub fn for_copy(
        sh: &Shared<'_>,
        op: &Op,
        source: &VMeta,
        before: Option<&VMeta>,
        prior_digest: Option<&str>,
    ) -> io::Result<Option<Self>> {
        let Some((root, left, right)) = sh.lease.recovery() else {
            return Ok(None);
        };
        let (exec, other) = sh.exec_other(&op.side);
        let supported =
            |backend: &dyn Vfs| backend.local_root().is_some() || backend.caps().protocol == "sftp";
        if ![exec, other].iter().any(|v| v.caps().protocol == "sftp")
            || source.size < 1024 * 1024
            || !supported(exec.as_ref())
            || !supported(other.as_ref())
        {
            return Ok(None);
        }
        let key = slot_key(
            sh.source.as_ref(),
            left,
            sh.target.as_ref(),
            right,
            &op.side,
            &op.path,
        )?;
        let name =
            RootRelativePath::new(format!("transfer-{}", key.to_hex())).map_err(|_| invalid())?;
        let mut binding = serde_json::to_vec(&(
            &op.action,
            op.size,
            op.mtime_ms,
            op.mode,
            &op.hash,
            fingerprint(source),
            before.map(fingerprint),
            prior_digest,
        ))?;
        // Keep the receipt slot tied to the destination. Changing only the
        // source spelling must invalidate a partial transfer in that slot.
        if let Some(origin) = &op.from {
            serde_json::to_writer(&mut binding, origin)?;
        }
        Ok(Some(Self {
            root: root.clone(),
            name,
            key: *key.as_bytes(),
            binding: *blake3::hash(&binding).as_bytes(),
            description: Some(Description {
                job: sh.ctx.label.as_ref().map(|label| label.name.clone()),
                job_id: sh.ctx.label.as_ref().and_then(|label| label.job_id.clone()),
                target_index: sh.ctx.label.as_ref().and_then(|label| label.target_index),
                destination: exec.display(),
                path: RootRelativePath::try_from(op.path.as_str()).map_err(|_| invalid())?,
                side: op.side.clone(),
                local: exec.local_root().is_some(),
                size: source.size,
            }),
        }))
    }

    pub fn load(&self) -> io::Result<Option<(Record, std::fs::File)>> {
        let handle = match self.root.open_read(&self.name) {
            Ok(file) => file,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e),
        };
        let mut bytes = Vec::new();
        (&handle).take(MAX_RECEIPT + 1).read_to_end(&mut bytes)?;
        let record = match Record::decode(&self.key, &bytes) {
            Ok(record) => record,
            Err(error) => {
                // Untrusted bytes cannot select a stage, even for cleanup.
                // Quarantine only this local slot. A future Apply can start fresh.
                let saved = RootRelativePath::new(format!(
                    "rejected-{}",
                    crate::fs::vfs::random_name_token()?
                ))
                .map_err(|_| invalid())?;
                self.root.rename_noreplace(&self.name, &saved)?;
                self.root.sync_parent(&saved)?;
                return Err(io::Error::new(error.kind(), format!(
                    "{error}. Receipt set aside as {}. Review a fresh Compare before applying again", saved.as_str()
                )));
            }
        };
        if record.binding != self.binding {
            // A fresh Compare saw different inputs. Do not automatically turn
            // a retry into consent for a different replacement.
            self.reject()?;
            return Err(io::Error::new(io::ErrorKind::InvalidData,
                "source or destination changed since the interrupted transfer. Partial file left untouched. Review a fresh Compare before applying again"));
        }
        Ok(Some((record, handle)))
    }

    /// A valid receipt rejected by revalidation remains inspectable but
    /// leaves the active namespace. It can never be adopted automatically.
    pub(super) fn reject(&self) -> io::Result<()> {
        let saved = RootRelativePath::new(format!(
            "rejected-{}-{}",
            blake3::Hash::from(self.key).to_hex(),
            crate::fs::vfs::random_name_token()?
        ))
        .map_err(|_| invalid())?;
        self.root.rename_noreplace(&self.name, &saved)?;
        self.root.sync_parent(&saved)
    }

    fn write(&self, record: &Record, first: bool) -> io::Result<std::fs::File> {
        let body = serde_json::to_vec(record)?;
        if body.len() as u64 + 32 > MAX_RECEIPT {
            return Err(invalid());
        }
        let mut file = self.root.create_staged(&self.name)?;
        file.write_all(blake3::keyed_hash(&self.key, &body).as_bytes())?;
        file.write_all(&body)?;
        // The initial receipt must precede the first data byte. Later progress
        // is a hint: on restart we always reconcile the actual length and tail.
        file.seal(first)?;
        if first {
            file.commit_noreplace()?;
        } else {
            file.commit()?;
        }
        self.root.open_read(&self.name)
    }

    pub fn clear(&self, handle: &std::fs::File) -> io::Result<()> {
        self.root.remove_open_file(&self.name, handle)?;
        self.root.sync_parent(&self.name)
    }
}

impl Checkpoint {
    pub(super) fn create(slot: Slot, stage: PartialStage) -> io::Result<Self> {
        let record = Record {
            version: 2,
            description: slot.description.clone(),
            binding: slot.binding,
            stage,
            confirmed: 0,
            digest: *blake3::hash(&[]).as_bytes(),
        };
        let handle = slot.write(&record, true)?;
        Ok(Self {
            slot,
            record,
            handle,
        })
    }

    pub(super) fn adopt(slot: Slot, record: Record, handle: std::fs::File) -> Self {
        Self {
            slot,
            record,
            handle,
        }
    }

    pub(in crate::pipeline::apply::execute) fn progress(
        mut self,
        offset: u64,
        hash: &blake3::Hasher,
    ) -> io::Result<Self> {
        if self.record.confirmed == 0
            || offset.saturating_sub(self.record.confirmed) >= CHECKPOINT_INTERVAL
        {
            self.record.confirmed = offset;
            self.record.digest = *hash.finalize().as_bytes();
            // Windows can deny replacement while the previous receipt is
            // open. Keep its name intact until the staged rename succeeds.
            drop(self.handle);
            self.handle = self.slot.write(&self.record, false)?;
        }
        Ok(self)
    }

    pub(in crate::pipeline::apply::execute) fn reject(self) -> io::Result<()> {
        self.slot.reject()
    }

    pub(in crate::pipeline::apply::execute) fn retire(self) -> io::Result<()> {
        self.slot.clear(&self.handle)
    }
}
