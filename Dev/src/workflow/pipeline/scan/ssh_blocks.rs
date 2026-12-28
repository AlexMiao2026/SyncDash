//! Read-only server for explicitly enabled OpenSSH block proofs. The SSH command
//! has no path arguments. The client can request one large-file index or
//! bounded directory pages. Both replies bind every byte of the request.

mod directories;

use std::io::{self, Read, Write};
use std::path::PathBuf;

use super::digest::SampledDigestBuilder;
use crate::fs::local_root::LocalRoot;
use crate::fs::vfs::Vfs;
use crate::model::chunk::{
    BlockRequest, SSH_BLOCK_SIZE, SSH_INDEX_LIMIT, SSH_PROOF_MAGIC, SSH_REQUEST_LIMIT,
};

/// Compare, Apply and archive refresh must agree even when the server can
/// hash a file but lacks copy-data, or there is no previous file to reuse.
pub(crate) fn uses_full_evidence(delta: bool, source: &dyn Vfs, target: &dyn Vfs) -> bool {
    delta
        && ((source.local_root().is_some() && target.caps().block_proofs)
            || (target.local_root().is_some() && source.caps().block_proofs))
}

fn invalid() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidData,
        "invalid or stale SSH block request",
    )
}

pub fn serve(input: impl Read, mut output: impl Write) -> io::Result<()> {
    let mut bytes = Vec::new();
    input
        .take(crate::model::chunk::directory::MAX_REQUEST + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() as u64 > crate::model::chunk::directory::MAX_REQUEST {
        return Err(invalid());
    }
    let request: BlockRequest = serde_json::from_slice(&bytes).map_err(|_| invalid())?;
    if bytes.len() as u64 > SSH_REQUEST_LIMIT && !matches!(request, BlockRequest::Scan { .. }) {
        return Err(invalid());
    }
    let path = PathBuf::from(match &request {
        BlockRequest::File { root, .. }
        | BlockRequest::Scan { root, .. }
        | BlockRequest::Watch { root }
        | BlockRequest::Capabilities { root }
        | BlockRequest::Probe { root } => root,
    });
    if !path.is_absolute()
        || path
            .components()
            .any(|c| c == std::path::Component::ParentDir)
    {
        return Err(invalid());
    }
    let root = LocalRoot::open(path)?;
    let mut header = || -> io::Result<()> {
        output.write_all(SSH_PROOF_MAGIC)?;
        output.write_all(blake3::hash(&bytes).as_bytes())?;
        output.flush()
    };
    if matches!(request, BlockRequest::Watch { .. }) {
        header()?;
        return crate::fs::watch::journal::serve(root.display_path().to_path_buf(), output);
    }
    if matches!(request, BlockRequest::Capabilities { .. }) {
        header()?;
        output.write_all(crate::model::chunk::SSH_HELPER_FEATURES)?;
        return output.flush();
    }
    if let BlockRequest::Scan {
        listings, pages, ..
    } = request
    {
        if listings.is_empty() {
            directories::validate(&pages)?;
        } else {
            if !pages.is_empty() {
                return Err(invalid());
            }
            directories::validate_listings(&listings)?;
        }
        header()?;
        return directories::serve(&root, &listings, &pages, output);
    }
    let BlockRequest::File {
        rel, size, index, ..
    } = request
    else {
        return header();
    };
    if index && size > SSH_INDEX_LIMIT {
        return Err(invalid());
    }
    let entry = root.metadata_path(&rel)?;
    if !entry.is_file() || entry.len() != size {
        return Err(invalid());
    }
    let mut file = root.open_read(&rel)?;
    let before = file.metadata()?;
    if !before.is_file() || before.len() != size {
        return Err(invalid());
    }
    header()?;
    let (full, sample) = hash_blocks(&mut file, size, |_, part| {
        if index {
            output.write_all(blake3::hash(part).as_bytes())?;
        } else {
            output.write_all(b".")?;
        }
        output.flush()
    })?;
    let after = file.metadata()?;
    if after.len() != size
        || after.modified()? != before.modified()?
        || !root.same_open_file(&rel, &file)?
    {
        return Err(invalid());
    }
    output.write_all(full.as_bytes())?;
    output.write_all(sample.as_str().as_bytes())?;
    output.flush()
}

/// Produce the identical block boundaries and whole-file digest when the
/// previous version is on the client. The callback decides what to retain.
pub(crate) fn hash_blocks(
    file: &mut impl Read,
    size: u64,
    mut visit: impl FnMut(u64, &[u8]) -> io::Result<()>,
) -> io::Result<(blake3::Hash, crate::model::digest::Blake3Digest)> {
    let mut buf = vec![0; SSH_BLOCK_SIZE as usize];
    let mut full = blake3::Hasher::new();
    let mut sample = SampledDigestBuilder::new(size);
    let mut pos = 0;
    while pos < size {
        let n = SSH_BLOCK_SIZE.min(size - pos) as usize;
        let part = &mut buf[..n];
        file.read_exact(part)?;
        full.update(part);
        sample.update(pos, part);
        visit(pos, part)?;
        pos += n as u64;
    }
    if file.read(&mut buf[..1])? != 0 {
        return Err(invalid());
    }
    Ok((full.finalize(), sample.finish()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_directory_hit_still_detects_same_length_same_timestamp_changes() {
        use crate::model::chunk::directory::{Member, Page};
        use crate::model::digest::Blake3Digest;
        let dir = std::env::temp_dir().join(crate::foundation::token::random_token_128().unwrap());
        std::fs::create_dir(&dir).unwrap();
        let path = dir.join("one");
        let stamp = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_765_000_000);
        let set = |data: &[u8]| {
            std::fs::write(&path, data).unwrap();
            std::fs::File::options()
                .write(true)
                .open(&path)
                .unwrap()
                .set_modified(stamp)
                .unwrap();
        };
        let query = |prior: Option<Blake3Digest>, size| {
            let request = serde_json::to_vec(&BlockRequest::Scan {
                root: dir.to_str().unwrap().to_owned(),
                listings: Vec::new(),
                pages: vec![Page {
                    files: vec![Member {
                        path: "one".try_into().unwrap(),
                        size,
                        modified_secs: 1_765_000_000,
                    }],
                    prior,
                }],
            })
            .unwrap();
            let mut output = Vec::new();
            serve(&request[..], &mut output)?;
            let header = SSH_PROOF_MAGIC.len();
            assert_eq!(&output[..header], SSH_PROOF_MAGIC);
            assert_eq!(
                &output[header..header + 32],
                blake3::hash(&request).as_bytes()
            );
            Ok::<_, io::Error>(output.split_off(header + 32))
        };
        set(b"aaa");
        let cold = query(None, 3).unwrap();
        let id = Blake3Digest::parse(std::str::from_utf8(&cold[..64]).unwrap()).unwrap();
        assert_eq!(&cold[64..], blake3::hash(b"aaa").as_bytes());
        assert_eq!(query(Some(id.clone()), 3).unwrap(), cold[..64]);
        set(b"bbb");
        let changed = query(Some(id), 3).unwrap();
        assert_ne!(cold[..64], changed[..64]);
        assert_eq!(&changed[64..], blake3::hash(b"bbb").as_bytes());
        assert!(query(None, 1).is_err());
        std::fs::remove_file(&path).unwrap();
        assert!(query(None, 3).is_err());
        #[cfg(unix)]
        {
            std::fs::write(dir.join("other"), b"ccc").unwrap();
            std::os::unix::fs::symlink(dir.join("other"), &path).unwrap();
            assert!(query(None, 3).is_err());
            std::fs::remove_file(&path).unwrap();
            std::fs::remove_file(dir.join("other")).unwrap();
        }
        std::fs::remove_dir(dir).unwrap();
    }

    #[test]
    fn the_native_listing_vetoes_a_silent_sftp_omission_and_proves_complete_directories() {
        use crate::model::chunk::directory::{Listing, Member, Page};
        use crate::model::digest::Blake3Digest;
        let dir = std::env::temp_dir().join(crate::foundation::token::random_token_128().unwrap());
        std::fs::create_dir(&dir).unwrap();
        let path = dir.join("abc");
        let request = |names: &[&str], stamps: Vec<(u64, i64)>| {
            let wire = serde_json::to_vec(&BlockRequest::Scan {
                root: dir.to_str().unwrap().to_owned(),
                listings: vec![Listing {
                    path: "".try_into().unwrap(),
                    count: names.len() as u64,
                    names: Listing::fingerprint(names),
                    stamps,
                }],
                pages: vec![],
            })
            .unwrap();
            let mut out = Vec::new();
            serve(wire.as_slice(), &mut out)?;
            Ok::<_, io::Error>(out.split_off(SSH_PROOF_MAGIC.len() + 32))
        };
        assert_eq!(
            request(&[], vec![]).unwrap(),
            Listing::fingerprint(&[]).as_str().as_bytes()
        );
        std::fs::write(&path, b"hello").unwrap();
        assert!(request(&[], vec![]).is_err());
        assert!(request(&["other"], vec![]).is_err());
        assert!(request(&["abc"], vec![(5, 0), (1, 0)]).is_err());
        let stamp = std::fs::metadata(&path)
            .unwrap()
            .modified()
            .unwrap()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs() as i64;
        let page = Page {
            files: vec![Member {
                path: "abc".try_into().unwrap(),
                size: 5,
                modified_secs: stamp,
            }],
            prior: None,
        };
        let proof = page.digest(&[Blake3Digest::from_hash(blake3::hash(b"hello"))]);
        assert_eq!(
            request(&["abc"], vec![(5, stamp)]).unwrap(),
            proof.as_str().as_bytes()
        );
        assert!(request(&["abc"], vec![(4, stamp)]).is_err());
        std::fs::remove_file(path).unwrap();
        std::fs::remove_dir(dir).unwrap();
    }

    #[test]
    fn directory_evidence_rejects_ambiguous_mixed_and_unbounded_pages() {
        use crate::model::chunk::directory::{Member, Page, PAGE_FILES};
        let item = |name: &str, size| Member {
            path: name.try_into().unwrap(),
            size,
            modified_secs: 0,
        };
        let group = |files| Page { files, prior: None };
        assert!(directories::validate(&[]).is_err());
        for groups in [
            vec![group(vec![])],
            vec![group(vec![item("a", 0)]), group(vec![item("a", 0)])],
            vec![group(vec![item("a", 0), item("dir/b", 0)])],
            vec![group(vec![item("a", crate::model::chunk::DELTA_MIN_SIZE)])],
            vec![group(
                (0..=PAGE_FILES).map(|n| item(&n.to_string(), 0)).collect(),
            )],
            vec![group(
                (0..6)
                    .map(|n| item(&n.to_string(), 3 * 1024 * 1024))
                    .collect(),
            )],
            (0..90)
                .map(|n| group(vec![item(&n.to_string(), 3 * 1024 * 1024)]))
                .collect(),
        ] {
            assert!(directories::validate(&groups).is_err());
        }
    }

    #[test]
    fn proof_covers_tail_and_full_content_with_a_bound_request() {
        let dir = std::env::temp_dir().join(crate::foundation::token::random_token_128().unwrap());
        std::fs::create_dir(&dir).unwrap();
        let mut data = vec![5; SSH_BLOCK_SIZE as usize];
        data.extend_from_slice(b"tail");
        std::fs::write(dir.join("test file"), &data).unwrap();
        for index in [true, false] {
            let request = serde_json::to_vec(&BlockRequest::File {
                root: dir.to_str().unwrap().into(),
                rel: "test file".try_into().unwrap(),
                size: data.len() as u64,
                index,
            })
            .unwrap();
            let mut output = Vec::new();
            serve(&request[..], &mut output).unwrap();
            let mut expected = SSH_PROOF_MAGIC.to_vec();
            expected.extend_from_slice(blake3::hash(&request).as_bytes());
            if index {
                for part in data.chunks(SSH_BLOCK_SIZE as usize) {
                    expected.extend_from_slice(blake3::hash(part).as_bytes());
                }
            } else {
                expected.extend_from_slice(b"..");
            }
            expected.extend_from_slice(blake3::hash(&data).as_bytes());
            let digest =
                super::super::digest::sampled_digest(&dir.join("test file"), data.len() as u64)
                    .unwrap();
            expected.extend_from_slice(digest.as_str().as_bytes());
            assert_eq!(output, expected);
        }
        std::fs::remove_file(dir.join("test file")).unwrap();
        std::fs::remove_dir(dir).unwrap();
    }

    #[test]
    fn probe_requires_a_real_root_and_never_creates_a_file() {
        let dir = std::env::temp_dir().join(crate::foundation::token::random_token_128().unwrap());
        let request = serde_json::to_vec(&BlockRequest::Probe {
            root: dir.to_str().unwrap().into(),
        })
        .unwrap();
        let mut output = Vec::new();
        assert!(serve(&request[..], &mut output).is_err());
        assert!(!dir.exists());
        std::fs::create_dir(&dir).unwrap();
        serve(&request[..], &mut output).unwrap();
        assert_eq!(&output[..8], SSH_PROOF_MAGIC);
        assert_eq!(&output[8..], blake3::hash(&request).as_bytes());
        std::fs::remove_dir(dir).unwrap();
    }

    #[test]
    fn no_proof_for_invalid_paths_extra_fields_or_unbounded_input() {
        for request in [
            r#"{"kind":"file","root":".","rel":"x","size":1,"index":true}"#,
            r#"{"kind":"file","root":"/","rel":"../x","size":1,"index":false}"#,
            r#"{"kind":"file","root":"/","rel":"x","size":1,"index":false,"write":true}"#,
            &" ".repeat(SSH_REQUEST_LIMIT as usize + 1),
        ] {
            let mut output = Vec::new();
            assert!(serve(request.as_bytes(), &mut output).is_err());
            assert!(output.is_empty());
        }
    }
}
