//! Automatic retention belongs to this device and one saved job target.
//! A change to either folder identity or the effective job revokes its use.
use super::{fingerprint, invalid, CleanupPolicy, Pair, Scope};
use crate::foundation::{
    dirs,
    path::RootRelativePath,
    token::{is_lower_hex, random_token_128, TOKEN_HEX_LEN},
};
use crate::fs::local_root::LocalRoot;
use crate::job::{config_revision, Job};
use std::{
    fs::File,
    io::{self, Read, Write},
    path::PathBuf,
};

#[derive(serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Grant {
    schema: u8,
    pub nonce: String,
    revision: String,
    binding: String,
    pub policy: Option<CleanupPolicy>,
}

pub(super) fn binding(pair: Pair<'_>, scope: &Scope) -> io::Result<String> {
    fingerprint(&(
        "recovery-pair-v1",
        &pair.job.job_id,
        &scope.id,
        &scope.source,
        &scope.target,
        pair.source.identity(),
        pair.target.identity(),
        config_revision(pair.job).map_err(io::Error::other)?,
    ))
}

pub(super) fn directory() -> PathBuf {
    dirs::data_dir().join("recovery-policy")
}

fn path(job: &Job) -> io::Result<RootRelativePath> {
    if !is_lower_hex(&job.job_id, TOKEN_HEX_LEN) || job.targets.len() != 1 {
        return Err(invalid("Choose one saved job target for cleanup."));
    }
    let key = fingerprint(&("cleanup-v1", &job.job_id, &job.source, &job.targets))?;
    RootRelativePath::new(format!("{key}.json")).map_err(io::Error::other)
}

pub(super) fn lock(job: &Job) -> io::Result<(LocalRoot, File)> {
    let slot = path(job)?;
    let root = LocalRoot::create(directory())?;
    let name =
        RootRelativePath::new(format!("{}.lock", slot.as_str())).map_err(io::Error::other)?;
    let lock = root.open_lock_file(&name)?;
    lock.try_lock()
        .map_err(|_| io::Error::other("This job is already updating its cleanup policy."))?;
    Ok((root, lock))
}

pub(super) fn read(job: &Job) -> io::Result<Option<Grant>> {
    let file = match LocalRoot::open(directory()).and_then(|root| root.open_read(&path(job)?)) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    };
    let mut bytes = Vec::new();
    file.take(8193).read_to_end(&mut bytes)?;
    if !(33..=8192).contains(&bytes.len()) || &bytes[..32] != blake3::hash(&bytes[32..]).as_bytes()
    {
        return Err(invalid(
            "Saved cleanup approval is damaged. Automatic cleanup is disabled.",
        ));
    }
    let grant: Grant = serde_json::from_slice(&bytes[32..])?;
    if grant.schema != 1
        || !is_lower_hex(&grant.nonce, TOKEN_HEX_LEN)
        || !is_lower_hex(&grant.revision, 64)
        || (grant.policy.is_some() && !is_lower_hex(&grant.binding, 64))
    {
        return Err(invalid("Invalid cleanup approval."));
    }
    if let Some(policy) = grant.policy {
        policy.validate()?;
        if !policy.automatic {
            return Err(invalid("Missing automatic cleanup consent."));
        }
    }
    Ok(Some(grant))
}

impl Grant {
    pub fn current(&self, job: &Job) -> io::Result<Option<CleanupPolicy>> {
        let revision = config_revision(job).map_err(io::Error::other)?;
        Ok(self.policy.filter(|_| revision == self.revision))
    }

    pub fn approved(&self, pair: Pair<'_>, scope: &Scope) -> io::Result<Option<CleanupPolicy>> {
        if self.binding != binding(pair, scope)? {
            return Ok(None);
        }
        self.current(pair.job)
    }
}

pub(super) fn save(
    root: &LocalRoot,
    job: &Job,
    binding: String,
    policy: Option<CleanupPolicy>,
) -> io::Result<()> {
    let grant = Grant {
        schema: 1,
        nonce: random_token_128().map_err(|e| io::Error::other(e.to_string()))?,
        revision: config_revision(job).map_err(io::Error::other)?,
        binding,
        policy,
    };
    let bytes = serde_json::to_vec(&grant)?;
    let mut stage = root.create_staged(&path(job)?)?;
    stage.write_all(blake3::hash(&bytes).as_bytes())?;
    stage.write_all(&bytes)?;
    stage.seal(true)?;
    stage.commit()
}
