//! Within one capture, equal measurements and path components share synthetic values.
//! There is no persistent map from test identities to user data.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use serde_json::{json, Value};
use syncdash::model::digest::{digest_body, is_sampled_digest};
use syncdash::model::plan::Op;
use syncdash::model::table::{FileIdentityObservation, ObservedEntry};
use syncdash::pipeline::compare::evidence::{RowMeta, SideMeta};

pub(super) struct Aliases<'a> {
    names: BTreeMap<&'a str, usize>,
    times: BTreeMap<i64, i64>,
    sizes: BTreeMap<u64, u64>,
    identities: HashMap<&'a str, usize>,
}

impl<'a> Aliases<'a> {
    pub(super) fn new(
        paths: &HashSet<&'a str>,
        entries: impl Iterator<Item = &'a ObservedEntry>,
        window: i64,
    ) -> Self {
        let components: BTreeSet<_> = paths.iter().flat_map(|p| p.split('/')).collect();
        let names = components
            .into_iter()
            .enumerate()
            .map(|(i, name)| (name, i))
            .collect();
        let mut times = BTreeMap::new();
        let mut sizes = BTreeMap::from([(0, 0)]);
        let mut identities = HashMap::new();
        for entry in entries {
            times.insert(entry.mtime_ms(), 0);
            sizes.insert(entry.size(), 0);
            if let Some(digest) = entry.as_file().and_then(|f| f.identity.digest()) {
                let next = identities.len() + 1;
                identities.entry(digest.as_str()).or_insert(next);
            }
        }
        // Clip gaps above the comparison window. This preserves order, equality and
        // the window verdict for every pair without disclosing any absolute time.
        let mut last = None;
        let mut now = 1_i64;
        for (&time, alias) in &mut times {
            if let Some(previous) = last {
                let gap = time.abs_diff(previous).min(window as u64 + 1);
                now = now.checked_add(i64::try_from(gap).unwrap()).unwrap();
            }
            *alias = now;
            last = Some(time);
        }
        // Retain the size class and ordering without copying the exact length.
        for (rank, (&bytes, alias)) in sizes.iter_mut().enumerate().skip(1) {
            *alias = (1 << bytes.ilog2()) + rank as u64;
        }
        Self {
            names,
            times,
            sizes,
            identities,
        }
    }

    pub(super) fn path(&self, path: &str) -> String {
        path.split('/')
            .map(|name| format!("p{:04}", self.names[name]))
            .collect::<Vec<_>>()
            .join("/")
    }

    pub(super) fn size(&self, bytes: u64) -> u64 {
        self.sizes[&bytes]
    }

    fn digest(&self, hash: &str) -> String {
        let prefix = if is_sampled_digest(hash) { "~" } else { "" };
        format!("{prefix}{:064x}", self.identities[digest_body(hash)])
    }

    pub(super) fn entry(&self, entry: &ObservedEntry) -> Value {
        let path = self.path(entry.path().as_str());
        let mtime_ms = self.times[&entry.mtime_ms()];
        let Some(file) = entry.as_file() else {
            return json!({"kind":"directory","observation":{"path":path,"mtime_ms":mtime_ms}});
        };
        let identity = match &file.identity {
            FileIdentityObservation::FullBlake3 { digest } => {
                json!({"kind": "full_blake3", "digest": self.digest(digest.as_str())})
            }
            FileIdentityObservation::SampledBlake3 { digest } => {
                json!({"kind": "sampled_blake3", "digest": self.digest(digest.as_str())})
            }
            FileIdentityObservation::Unreadable => json!({"kind":"unreadable"}),
            FileIdentityObservation::SizeAndMtime => unreachable!("validated sampled snapshot"),
        };
        json!({"kind":"file","observation":{
            "path":path,"mtime_ms":mtime_ms,"size":self.sizes[&file.size],"identity":identity,
            "file_system_id":null,"mode":null,"previous_identities":[]
        }})
    }

    pub(super) fn operation(&self, op: &Op, metadata: Option<&RowMeta>) -> (Op, Option<RowMeta>) {
        assert!(matches!(
            op.reason.as_str(),
            "only-in-source"
                | "gone-from-source"
                | "dir-gone-from-source"
                | "differs-master-wins"
                | "move-detected-by-hash"
                | "rename-detected-by-hash"
                | "evidence-unavailable (content unreadable on one side)"
        ));
        let meta = |m: SideMeta| SideMeta {
            size: self.sizes[&m.size],
            mtime_ms: self.times[&m.mtime_ms],
        };
        (
            Op {
                prior: None,
                path: self.path(&op.path),
                from: op.from.as_deref().map(|p| self.path(p)),
                side: op.side.clone(),
                action: op.action.clone(),
                reason: op.reason.clone(),
                hash: op.hash.as_deref().map(|h| self.digest(h)),
                size: op.size.map(|s| self.sizes[&s]),
                mtime_ms: op.mtime_ms.map(|t| self.times[&t]),
                link: None,
                mode: None,
            },
            metadata.map(|m| RowMeta {
                src: m.src.map(meta),
                dst: m.dst.map(meta),
            }),
        )
    }
}
