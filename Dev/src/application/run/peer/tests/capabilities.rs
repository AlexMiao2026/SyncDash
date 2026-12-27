mod apply_capability_tests {
    use crate::job::Job;
    use crate::model::plan::{Action, Op, Side};
    use crate::pipeline::guard::caps::CapSeverity;
    use crate::run::peer::apply_capabilities;

    fn peer_plan_header(ops: usize) -> crate::model::plan::PlanHeader {
        crate::model::plan::PlanHeader {
            schema: crate::model::plan::PLAN_SCHEMA,
            kind: "plan".into(),
            mode: "mirror".into(),
            generated_at_ms: 1_700_000_000_000,
            source_root: "/source".into(),
            source_host: crate::foundation::machine::host_name(),
            target_root: "/srv/data".into(),
            target_host: "host".into(),
            op_count: ops as u64,
            conflict_count: 0,
            source_entries: 1,
            target_entries: 1,
            source_excluded: 0,
            target_excluded: 0,
            source_walk_errors: 0,
            target_walk_errors: 0,
            source_walk_err_samples: Vec::new(),
            target_walk_err_samples: Vec::new(),
            source_icloud_stubs: 0,
            target_icloud_stubs: 0,
            source_icloud_stub_samples: Vec::new(),
            target_icloud_stub_samples: Vec::new(),
            source_unread_paths: Vec::new(),
            target_unread_paths: Vec::new(),
            source_unread_entries: 0,
            target_unread_entries: 0,
            conflict_choices: None,
            shared_history: None,
        }
    }

    fn target_write() -> Op {
        Op {
            prior: None,
            side: Side::Target,
            action: Action::Delete,
            path: "old.txt".into(),
            from: None,
            size: None,
            mtime_ms: None,
            hash: None,
            link: None,
            mode: None,
            reason: "test".into(),
        }
    }

    #[test]
    fn peer_limitations_are_structured_only_when_the_peer_side_writes() {
        let job = Job {
            source: "/source".into(),
            targets: vec!["peer://host/srv/data".into()],
            ..Job::default()
        };
        let selected = job.select_target(0).unwrap();
        let report = apply_capabilities(&selected, &[target_write()]);
        assert!(report.items.iter().any(|item| {
            item.feature == "min_free_pct" && item.severity == CapSeverity::Degraded
        }));

        let mut source = target_write();
        source.side = Side::Source;
        assert!(apply_capabilities(&selected, &[source]).items.is_empty());
    }

    #[test]
    fn required_markers_are_enforced_locally_and_requested_from_the_peer() {
        use crate::run::peer::{configuration::build_peer_scan_arguments, preflight_peer_job};
        let root = std::env::temp_dir().join(crate::foundation::token::random_token_128().unwrap());
        std::fs::create_dir(&root).unwrap();
        let job = Job {
            source: root.to_string_lossy().into_owned(),
            targets: vec!["peer://host/srv/data".into()],
            require_marker: true,
            ..Job::default()
        };
        let selected = job.select_target(0).unwrap();
        let mut plan = crate::model::plan::Plan {
            header: peer_plan_header(1),
            ops: vec![target_write()],
        };
        plan.header.source_root.clone_from(&job.source);
        let options = build_peer_scan_arguments(&job, &plan.header.target_root);
        assert!(options.iter().any(|s| s == "--require-marker"));
        assert!(options.iter().any(|s| s == "--progress"));
        let report = apply_capabilities(&selected, &plan.ops);
        assert!(report
            .items
            .iter()
            .all(|item| item.feature != "require_marker"));
        assert!(!preflight_peer_job(&selected, &plan, &plan.ops).ok());
        assert!(crate::run::peer::require_marker(&root).is_err());
        let (marker, _) = crate::pipeline::guard::marker::write_marker(&root, "test", "").unwrap();
        crate::run::peer::require_marker(&root).unwrap();
        assert!(preflight_peer_job(&selected, &plan, &plan.ops).ok());
        std::fs::write(&marker, b"corrupt").unwrap();
        assert!(crate::run::peer::require_marker(&root).is_err());
        std::fs::remove_file(marker).unwrap();
        std::fs::remove_dir(root).unwrap();
    }

    #[test]
    fn mismatched_roots_and_missing_pulls_stop_before_opening_ssh() {
        use crate::run::peer::preflight_peer_job;
        let root = std::env::temp_dir().join(crate::foundation::token::random_token_128().unwrap());
        std::fs::create_dir(&root).unwrap();
        let job = Job {
            source: root.to_string_lossy().into_owned(),
            targets: vec!["peer://host/srv/data".into()],
            ..Job::default()
        };
        let selected = job.select_target(0).unwrap();
        let mut plan = crate::model::plan::Plan {
            header: peer_plan_header(1),
            ops: vec![target_write()],
        };
        assert!(!preflight_peer_job(&selected, &plan, &plan.ops).ok());
        plan.header.source_root.clone_from(&job.source);
        assert!(preflight_peer_job(&selected, &plan, &plan.ops).ok());
        plan.ops[0].side = Side::Source;
        let verdict = preflight_peer_job(&selected, &plan, &plan.ops);
        assert!(verdict
            .blockers
            .iter()
            .any(|message| message.contains("|mount=")));
        plan.header.target_root = "/unrelated".into();
        plan.ops[0].side = Side::Target;
        assert!(!preflight_peer_job(&selected, &plan, &plan.ops).ok());
        std::fs::remove_dir(root).unwrap();
    }
}
