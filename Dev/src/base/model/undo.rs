//! Journal of intended and completed file operations. No entry can provide an
//! absolute backup path, an endpoint or a new destination for a restore.

use super::{digest::Blake3Digest, plan::Side};
use crate::foundation::path::{EntryName, RootRelativePath};
use serde::{Deserialize, Serialize};

#[derive(Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum Image {
    File {
        digest: Blake3Digest,
        size: u64,
        mtime_ms: i64,
        mode: Option<u32>,
    },
    Link {
        target: String,
    },
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum Retained {
    Trash { batch: u64 },
    LocalTrash { batch: u64 },
    Version { id: EntryName },
    MoveHold { name: EntryName },
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub(crate) enum Inverse {
    Retire {
        published: Image,
    },
    Replace {
        published: Image,
        original: Image,
        store: Retained,
    },
    Recover {
        original: Image,
        store: Retained,
    },
    Rename {
        published: Image,
        from: RootRelativePath,
        peer_copy: Option<RootRelativePath>,
    },
    Mode {
        published: Image,
        previous: u32,
    },
    Directory,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Change {
    pub side: Side,
    pub path: RootRelativePath,
    pub inverse: Inverse,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Receipt {
    pub schema: u8,
    pub recorded_ms: u64,
    pub source_ledger: String,
    pub target_ledger: String,
    pub scope: String,
    pub plan: String,
    pub changes: Vec<Change>,
}
