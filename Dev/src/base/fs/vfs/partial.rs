//! A checkpoint can select one random sibling of an authorized destination.
//! It cannot supply a directory, an absolute path, or the destination itself.

use crate::foundation::names::TEMP_PREFIX;
use crate::foundation::path::{split_parent, RootRelativePath};
use crate::foundation::token::{is_lower_hex, TOKEN_HEX_LEN};

use super::{VfsError, VfsErrorKind, VfsResult};

pub(crate) const OVERLAP: usize = 64 * 1024;

#[derive(serde::Serialize, serde::Deserialize, Debug)]
#[serde(deny_unknown_fields)]
pub struct PartialStage {
    token: String,
    local_identity: Option<(u64, u64)>,
}

impl PartialStage {
    pub(super) fn from_temp(temp: &str, local_identity: Option<(u64, u64)>) -> VfsResult<Self> {
        let (_, token) = temp.rsplit_once('.').ok_or_else(invalid)?;
        if !is_lower_hex(token, TOKEN_HEX_LEN) {
            return Err(invalid());
        }
        Ok(Self {
            token: token.to_owned(),
            local_identity,
        })
    }

    pub(crate) fn relative(&self, destination: &str, local: bool) -> VfsResult<RootRelativePath> {
        if self.local_identity.is_some() != local || !is_lower_hex(&self.token, TOKEN_HEX_LEN) {
            return Err(invalid());
        }
        let (parent, base) = split_parent(destination);
        let stem = if local { "stage" } else { base };
        RootRelativePath::new(format!("{parent}{TEMP_PREFIX}{stem}.{}", self.token))
            .map_err(|_| invalid())
    }

    pub(super) fn local_identity(&self) -> VfsResult<(u64, u64)> {
        self.local_identity.ok_or_else(invalid)
    }
}

fn invalid() -> VfsError {
    VfsError::new(VfsErrorKind::Protocol, "invalid private staging identity")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stage_identity_cannot_redirect_or_cross_backends() {
        let name = format!(
            "folder/{TEMP_PREFIX}report.bin.{}",
            "a".repeat(TOKEN_HEX_LEN)
        );
        let remote = PartialStage::from_temp(&name, None).unwrap();
        assert_eq!(
            remote
                .relative("folder/report.bin", false)
                .unwrap()
                .as_str(),
            name
        );
        assert!(remote.relative("folder/report.bin", true).is_err());
        let mut local = PartialStage::from_temp(&name, Some((1, 2))).unwrap();
        assert!(local.relative("folder/report.bin", false).is_err());
        assert!(local.relative("../report.bin", true).is_err());
        local.token = "../different".into();
        assert!(local.relative("folder/report.bin", true).is_err());
    }
}
