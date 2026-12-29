//! Two independent client archives, one physical pair, reversed initiators.
use super::*;
use crate::fs::vfs::memory::MemVfs;
use crate::model::plan::Action;
use crate::run::{e2e, local};

mod recovery;
mod resolutions;
mod watch;

struct Hosts {
    a: Arc<MemVfs>,
    b: Arc<MemVfs>,
    jobs: [Job; 2],
}

impl Hosts {
    fn new() -> Self {
        let tag = format!("shared-{}", getrandom::u64().unwrap());
        let path = std::env::temp_dir().join(&tag);
        std::fs::create_dir(&path).unwrap();
        let job = |name: &str| Job {
            mode: "sync".into(),
            shared_history: true,
            archive: Some(path.join(name)),
            ..e2e::bare_job()
        };
        Self {
            a: Arc::new(MemVfs::new(&format!("{tag}-a"))),
            b: Arc::new(MemVfs::new(&format!("{tag}-b"))),
            jobs: [job("a.jsonl"), job("b.jsonl")],
        }
    }

    fn roots(&self, client: usize) -> (Arc<dyn Vfs>, Arc<dyn Vfs>) {
        if client == 0 {
            (self.a.clone(), self.b.clone())
        } else {
            (self.b.clone(), self.a.clone())
        }
    }

    fn compare(&self, client: usize) -> io::Result<Plan> {
        let (a, b) = self.roots(client);
        Ok(local::compare_resolved(&self.jobs[client], &a, &b, &RunCtx::null())?.plan)
    }

    fn apply(&self, client: usize, plan: &Plan, errors: u64) {
        let (transcript, ctx) = e2e::watched();
        let (a, b) = self.roots(client);
        let ops: Vec<_> = plan
            .ops
            .iter()
            .filter(|o| o.action.is_executable())
            .cloned()
            .collect();
        let result = local::apply_resolved(
            &self.jobs[client],
            plan,
            &ops,
            &a,
            &b,
            None,
            false,
            std::time::Instant::now(),
            &ctx,
        );
        assert_eq!(result.errors, errors, "{}", transcript.text());
        assert_eq!(result.done, if errors == 0 { ops.len() as u64 } else { 0 });
    }

    fn initial(&self) {
        self.a.seed_bytes("one", b"original", 10);
        self.b.seed_bytes("two", b"original", 11);
        let plan = self.compare(0).unwrap();
        assert!(self.a.stat(".syncdash.lock").unwrap().is_none());
        assert!(!self.jobs[0].archive.as_ref().unwrap().exists());
        self.apply(0, &plan, 0);
    }
}

impl Drop for Hosts {
    fn drop(&mut self) {
        let dir = self.jobs[0].archive.as_deref().unwrap().parent().unwrap();
        for file in std::fs::read_dir(dir).unwrap().flatten() {
            let _ = std::fs::remove_file(file.path());
        }
        let _ = std::fs::remove_dir(dir);
    }
}

#[test]
fn a_missing_archive_parent_cannot_hide_a_path_inside_a_sync_folder() {
    let hosts = Hosts::new();
    let mut job = hosts.jobs[0].clone();
    let parent = job
        .archive
        .as_deref()
        .unwrap()
        .parent()
        .unwrap()
        .to_path_buf();
    let folder = parent.join("data");
    std::fs::create_dir(&folder).unwrap();
    let source =
        Arc::new(crate::fs::vfs::local::LocalVfs::open(folder.clone()).unwrap()) as Arc<dyn Vfs>;
    let target = hosts.b.clone() as Arc<dyn Vfs>;
    let allowed = |job: &Job| {
        Pair {
            job,
            source: &source,
            target: &target,
        }
        .local_archive()
        .is_ok()
    };
    for name in [
        "data/archive.jsonl",
        "data/new/archive.jsonl",
        "missing/../data/archive.jsonl",
    ] {
        job.archive = Some(parent.join(name));
        assert!(!allowed(&job), "{name}");
    }
    job.archive = Some(parent.join("new/archive.jsonl"));
    assert!(allowed(&job));
    assert!(!parent.join("new").exists());
    drop(source);
    std::fs::remove_dir(folder).unwrap();
}

#[test]
fn require_durable_history_on_the_sending_side_before_writes() {
    let mut hosts = Hosts::new();
    hosts.jobs[0].fsync = false;
    hosts.a = Arc::new(MemVfs::new("sending-only").without(|caps| {
        caps.protocol = "sftp";
        caps.fsync = crate::fs::vfs::Support::No;
    }));
    hosts.a.seed_bytes("one", b"original", 10);
    let plan = hosts.compare(0).unwrap();
    let (a, b) = hosts.roots(0);
    let verdict = local::preflight_resolved(&hosts.jobs[0], &plan, &plan.ops, &a, &b);
    assert!(verdict
        .blockers
        .iter()
        .any(|s| s.contains("fsync@openssh.com")));
    hosts.apply(0, &plan, 1);
    assert!(b.stat("one").unwrap().is_none());
    assert!(a.stat(".syncdash.lock").unwrap().is_none());
}

#[test]
fn reversed_initiators_share_deletions_and_same_timestamp_edits() {
    let hosts = Hosts::new();
    hosts.initial();
    hosts.b.remove_file("one").unwrap();
    hosts.a.seed_bytes("two", b"modified", 11);
    let plan = hosts.compare(1).unwrap();
    assert!(plan
        .ops
        .iter()
        .any(|op| op.action == Action::Delete && op.path == "one"));
    assert!(plan
        .ops
        .iter()
        .any(|op| op.action == Action::Update && op.path == "two"));
    hosts.apply(1, &plan, 0);
    assert!(hosts.a.stat("one").unwrap().is_none());
    assert!(hosts.compare(0).unwrap().ops.is_empty());
    hosts.a.remove_file("two").unwrap();
    let plan = hosts.compare(0).unwrap();
    assert_eq!(plan.ops[0].action, Action::Delete);
    hosts.apply(0, &plan, 0);
    assert!(hosts.compare(1).unwrap().ops.is_empty());
}

#[test]
fn lease_gate_refuses_a_new_generation_even_for_an_unrelated_copy() {
    let hosts = Hosts::new();
    hosts.initial();
    hosts.a.seed_bytes("next", b"pending", 20);
    let stale = hosts.compare(0).unwrap();
    hosts.b.seed_bytes("later", b"second", 21);
    let plan = hosts.compare(1).unwrap();
    let (s, t) = hosts.roots(1);
    let selected: Vec<_> = plan
        .ops
        .iter()
        .filter(|op| op.path == "later")
        .cloned()
        .collect();
    assert_eq!(
        local::apply_resolved(
            &hosts.jobs[1],
            &plan,
            &selected,
            &s,
            &t,
            None,
            false,
            std::time::Instant::now(),
            &RunCtx::null()
        )
        .done,
        1
    );
    hosts.apply(0, &stale, 1);
    assert!(hosts.b.stat("next").unwrap().is_none());
    hosts.apply(0, &hosts.compare(0).unwrap(), 0);
}

#[test]
fn conflict_survives_reversal_and_unrelated_apply() {
    let hosts = Hosts::new();
    hosts.initial();
    hosts.a.remove_file("one").unwrap();
    hosts.b.seed_bytes("one", b"modified", 10);
    hosts.b.seed_bytes("new", b"new", 11);
    let plan = hosts.compare(1).unwrap();
    assert_eq!(plan.header.conflict_count, 1);
    hosts.apply(1, &plan, 0);
    let next = hosts.compare(0).unwrap();
    assert_eq!(next.header.conflict_count, 1);
    assert!(!next.ops.iter().any(|op| op.action.is_executable()));
}

#[test]
fn corrupted_split_or_rolled_back_history_never_authorizes_delete() {
    let hosts = Hosts::new();
    hosts.initial();
    let (source, target) = hosts.roots(0);
    let pair = Pair {
        job: &hosts.jobs[0],
        source: &source,
        target: &target,
    };
    let dir = pair.observe().unwrap().directory.unwrap();
    let name = dir.head().unwrap();
    let folder = source
        .read_dir_names(".syncdash")
        .unwrap()
        .into_iter()
        .find(|(s, _)| s.as_str().starts_with("shared-v1-"))
        .unwrap();
    let path = format!(".syncdash/{}/{name}", folder.0.as_str());
    hosts.b.seed_bytes(&path, b"truncated", 11);
    assert!(hosts.compare(1).is_err());
    hosts.b.remove_file(&path).unwrap();
    assert!(hosts.compare(0).is_err());
    hosts.a.remove_file(&path).unwrap();
    assert!(hosts.compare(0).is_err());
}

#[test]
fn damage_under_an_unchanged_name_during_apply_blocks_the_next_agreement() {
    use crate::pipeline::apply::LeasedHistory;
    let hosts = Hosts::new();
    hosts.initial();
    let (source, target) = hosts.roots(0);
    let job = &hosts.jobs[0];
    let pair = Pair {
        job,
        source: &source,
        target: &target,
    };
    hosts.a.seed_bytes("both", b"agreed", 20);
    hosts.b.seed_bytes("both", b"agreed", 20);
    let plan = hosts.compare(0).unwrap();
    let ctx = RunCtx::null();
    let mut transaction = Transaction::new(pair, &plan, &ctx);
    transaction.before([1, 1], &|| Ok(())).unwrap();
    let pin = job.archive.as_ref().unwrap();
    let previous = std::fs::read(pin).unwrap();
    let head = pair.capture().unwrap().revision.head.unwrap();
    let folder = source
        .read_dir_names(".syncdash")
        .unwrap()
        .into_iter()
        .find(|(s, _)| s.as_str().starts_with("shared-v1-"))
        .unwrap();
    let path = format!(".syncdash/{}/{head}", folder.0.as_str());
    let mut bytes = Vec::new();
    std::io::Read::read_to_end(&mut target.open_read(&path).unwrap(), &mut bytes).unwrap();
    bytes[0] ^= 1;
    hosts.b.seed_bytes(&path, &bytes, 1);
    let error = transaction
        .publish(&Default::default(), &|| Ok(()))
        .unwrap_err();
    assert!(error.to_string().contains("contents changed"), "{error}");
    assert_eq!(std::fs::read(pin).unwrap(), previous);
    assert_eq!(pair.capture().unwrap().revision.head, Some(head));
}

#[test]
fn filters_and_case_policy_are_bound_across_clients() {
    let mut hosts = Hosts::new();
    hosts.initial();
    hosts.jobs[1].exclude.push("*.tmp".into());
    assert!(hosts.compare(1).is_err());
    hosts.jobs[1].exclude.clear();
    hosts.jobs[1].case_sensitive = true;
    assert!(hosts.compare(1).is_err());
}

#[test]
fn history_pages_pin_the_head_and_verify_both_copies_from_each_writer() {
    let hosts = Hosts::new();
    let (source, target) = hosts.roots(1);
    let reversed = Pair {
        job: &hosts.jobs[1],
        source: &source,
        target: &target,
    };
    assert_eq!(timeline::page(reversed, 0, None).unwrap().total, 0);
    assert!(source.stat(".syncdash").unwrap().is_none());
    hosts.initial();
    let initial = timeline::page(reversed, 0, None).unwrap();
    assert_eq!(initial.total, 1);
    assert_eq!(initial.versions[0].files, 2);
    assert_eq!(initial.versions[0].bytes, 16);
    for i in 0..5 {
        hosts.b.seed_bytes(&format!("add-{i}"), b"data", 20 + i);
        hosts.apply(1, &hosts.compare(1).unwrap(), 0);
    }
    assert!(timeline::page(reversed, 1, initial.head.as_deref()).is_err());
    let page = timeline::page(reversed, 0, None).unwrap();
    assert_eq!(page.total, 6);
    assert_eq!(page.versions.len(), 5);
    assert_eq!(page.versions[0].generation, 6);
    assert_eq!(page.versions[0].bytes, 36);
    let last = timeline::page(reversed, 5, page.head.as_deref()).unwrap();
    assert_eq!(last.versions[0].generation, 1);
    let dir = reversed.observe().unwrap().directory.unwrap();
    let name = initial.head.unwrap();
    let folder = source
        .read_dir_names(".syncdash")
        .unwrap()
        .into_iter()
        .find(|(s, _)| s.as_str().starts_with("shared-v1-"))
        .unwrap();
    assert!(dir.names.contains(&name));
    hosts.a.seed_bytes(
        &format!(".syncdash/{}/{name}", folder.0.as_str()),
        b"truncated",
        1,
    );
    assert!(timeline::page(reversed, 5, page.head.as_deref()).is_err());
}

#[test]
fn missing_ledger_on_a_new_initiator_cannot_reset_a_shared_baseline() {
    let hosts = Hosts::new();
    hosts.initial();
    hosts.a.remove_file(".syncdash.lock").unwrap();
    assert!(hosts.compare(1).is_err());
}
