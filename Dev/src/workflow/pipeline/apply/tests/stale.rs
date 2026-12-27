//! Changes to either root after Compare must not silently turn an authorized operation into
//! a different write.

use super::*;
use crate::pipeline::{compare, scan};

mod resume;

fn mirror(source: &Arc<MemVfs>, target: &Arc<MemVfs>) -> crate::model::plan::Plan {
    let options = scan::ScanOptions {
        hash: true,
        sampled: true,
        use_cache: false,
        symlinks_direct: false,
        filter: crate::pipeline::filter::PathFilter::build(&[], &[]),
    };
    let scan = |root: &Arc<MemVfs>, phase| {
        scan::scan_root(
            &(root.clone() as Arc<dyn Vfs>),
            &options,
            &RunCtx::null(),
            phase,
        )
        .unwrap()
    };
    compare::compare(
        &scan(source, scan::ScanStage::Source),
        &scan(target, scan::ScanStage::Target),
        "mirror",
        None,
        false,
        &compare::CompareOptions::default(),
    )
}

fn execute(source: &Arc<MemVfs>, target: &Arc<MemVfs>, ops: &[Op]) -> ApplyOutcome {
    apply_vfs(
        ops,
        &(source.clone() as Arc<dyn Vfs>),
        &(target.clone() as Arc<dyn Vfs>),
        &options(),
        &RunCtx::null(),
    )
}

#[test]
fn a_late_occupant_is_not_moved_to_trash_by_copy() {
    let source = Arc::new(MemVfs::new("late-source"));
    let target = Arc::new(MemVfs::new("late-target"));
    source.seed_bytes("file", b"planned", 1);
    target.seed_bytes("file", b"local", 2);
    target.seed_bytes("link", b"keep", 2);
    let mut link = copy_op("link", 0);
    link.link = Some("file".into());
    let out = execute(&source, &target, &[copy_op("file", 7), link]);
    assert_eq!((out.done, out.errors), (0, 2));
    assert_eq!(target.read_range("file", 0, 10).unwrap(), b"local");
    assert_eq!(target.read_range("link", 0, 10).unwrap(), b"keep");
}

#[test]
fn an_update_refuses_a_changed_or_missing_predecessor() {
    let source = Arc::new(MemVfs::new("during-source"));
    let target = Arc::new(MemVfs::new("during-target"));
    source.seed_bytes("file", b"new", 1);
    let mut update = copy_op("file", 3);
    update.action = Action::Update;
    let out = execute(&source, &target, std::slice::from_ref(&update));
    assert_eq!((out.done, out.errors), (0, 1));
    assert!(target.stat("file").unwrap().is_none());
    target.seed_bytes("file", b"old", 1);
    let edited = target.clone();
    source.set_read_hook(move |path, _| {
        if path == "file" {
            edited.seed_bytes("file", b"own", 2);
        }
    });
    let out = execute(&source, &target, &[update]);
    assert_eq!((out.done, out.errors), (0, 1));
    assert_eq!(target.read_range("file", 0, 10).unwrap(), b"own");
}

#[test]
fn a_failed_conflict_move_blocks_only_its_paired_update() {
    let source = Arc::new(MemVfs::new("dependent-source"));
    let target = Arc::new(MemVfs::new("dependent-target"));
    source.seed_bytes("file", b"new", 1);
    source.seed_bytes("other", b"independent", 1);
    target.seed_bytes("file", b"old", 1);
    target.seed_bytes("conflict", b"taken", 1);
    let mut moving = copy_op("conflict", 3);
    moving.action = Action::Move;
    moving.from = Some("file".into());
    let mut update = copy_op("file", 3);
    update.action = Action::Update;
    let out = execute(&source, &target, &[update, moving, copy_op("other", 11)]);
    assert_eq!((out.done, out.errors), (1, 2));
    assert_eq!(target.read_range("file", 0, 10).unwrap(), b"old");
    assert_eq!(target.read_range("conflict", 0, 10).unwrap(), b"taken");
    assert_eq!(target.read_range("other", 0, 11).unwrap(), b"independent");
}

#[test]
fn reversal_preserves_the_digest_when_a_copy_becomes_a_delete() {
    use crate::pipeline::compare::evidence::{reverse_op, RowMeta};
    let source = Arc::new(MemVfs::new("reverse-source"));
    let target = Arc::new(MemVfs::new("reverse-target"));
    source.seed_bytes("file", b"old", 1);
    let plan = mirror(&source, &target);
    let deletion = reverse_op(&plan.ops[0], &RowMeta::default()).unwrap();
    assert!(deletion.hash.is_some());
    let copy = reverse_op(&deletion, &RowMeta::default()).unwrap();
    assert_eq!(copy.hash, plan.ops[0].hash);
    source.seed_bytes("file", b"new", 1);
    let out = execute(&source, &target, &[deletion]);
    assert_eq!((out.done, out.errors), (0, 1));
    assert_eq!(source.read_range("file", 0, 10).unwrap(), b"new");
}

#[test]
fn a_delete_checks_the_compared_bytes_and_never_moves_a_replacement_directory() {
    let source = Arc::new(MemVfs::new("delete-source"));
    let target = Arc::new(MemVfs::new("delete-target"));
    for name in ["file", "directory", "unchanged"] {
        target.seed_bytes(name, b"old", 1);
    }
    let plan = mirror(&source, &target);
    target.seed_bytes("file", b"new", 1);
    target.remove_file("directory").unwrap();
    target.seed_bytes("directory/child", b"keep", 2);
    let out = execute(&source, &target, &plan.ops);
    assert_eq!((out.done, out.errors), (1, 2));
    assert_eq!(target.read_range("file", 0, 10).unwrap(), b"new");
    assert!(target.stat("directory").unwrap().is_some());
    assert_eq!(
        target.read_range("directory/child", 0, 10).unwrap(),
        b"keep"
    );
    assert!(target.stat("unchanged").unwrap().is_none());
}

#[test]
fn a_changed_sample_rejects_a_copy_even_without_write_verification() {
    let source = Arc::new(MemVfs::new("sample-source"));
    let target = Arc::new(MemVfs::new("sample-target"));
    let size = crate::pipeline::scan::digest::SAMPLE_MIN as usize;
    let mut bytes = vec![1u8; size];
    source.seed_bytes("file", &bytes, 1);
    let plan = mirror(&source, &target);
    let ops = &plan.ops;
    assert!(ops[0]
        .hash
        .as_deref()
        .is_some_and(crate::model::digest::is_sampled_digest));
    bytes[size / 2] ^= 1;
    source.seed_bytes("file", &bytes, 1);
    let out = execute(&source, &target, ops);
    assert_eq!((out.done, out.errors), (0, 1));
    assert!(target.stat("file").unwrap().is_none());
    bytes[size / 2] ^= 1;
    source.seed_bytes("file", &bytes, 1);
    let out = execute(&source, &target, ops);
    assert_eq!((out.done, out.errors), (1, 0));
}
