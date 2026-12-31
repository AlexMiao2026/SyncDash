//! Job-registry and editor wire contracts.

use serde::Serialize;
use syncdash::job::rigor::RigorResolved;

#[derive(Serialize, ts_rs::TS)]
#[cfg_attr(feature = "export-types", ts(export))]
#[ts(export_to = "../Dev/typescript/core/types/generated/")]
pub(crate) struct RigorSettingsDto {
    pub(crate) evidence: &'static str,
    pub(crate) use_cache: bool,
    pub(crate) escalate: bool,
    pub(crate) verify_writes: bool,
}

impl From<RigorResolved> for RigorSettingsDto {
    fn from(policy: RigorResolved) -> Self {
        Self {
            evidence: syncdash::pipeline::scan::evidence_tier(policy.hash, policy.sampled).as_str(),
            use_cache: policy.use_cache,
            escalate: policy.escalate,
            verify_writes: policy.verify_writes,
        }
    }
}

#[derive(Clone, Serialize, serde::Deserialize, ts_rs::TS)]
#[serde(deny_unknown_fields)]
#[cfg_attr(feature = "export-types", ts(export))]
#[ts(export_to = "../Dev/typescript/core/types/generated/")]
pub(crate) struct InspectionTarget {
    pub(crate) job_id: String,
    pub(crate) config_revision: String,
    #[ts(type = "number")]
    pub(crate) target_index: usize,
}

#[derive(Serialize, ts_rs::TS)]
#[cfg_attr(feature = "export-types", ts(export))]
#[ts(export_to = "../Dev/typescript/core/types/generated/")]
pub(crate) struct JobDto {
    pub(crate) job_id: String,
    pub(crate) name: String,
    pub(crate) mode: String,
    pub(crate) rigor: String,
    /// Configured settings after overrides, before a backend can require stronger evidence.
    pub(crate) rigor_resolved: RigorSettingsDto,
    pub(crate) source: String,
    /// Derived from the root phrase; no separate host field may duplicate that authority.
    pub(crate) is_peer_job: bool,
    pub(crate) shared_history: bool,
    pub(crate) ssh_checks: Vec<bool>,
    pub(crate) versioning: bool,
    pub(crate) delta: bool,
    #[ts(type = "number | null")]
    pub(crate) parallel: Option<usize>,
    pub(crate) include: Vec<String>,
    pub(crate) exclude: Vec<String>,
    #[ts(type = "number | null")]
    pub(crate) autoscan_interval_secs: Option<u64>,
    pub(crate) autoscan_auto_apply: bool,
    /// Review highlights shares at or above this threshold. 0 or >=1 disables the highlights.
    pub(crate) max_delete_ratio: f64,
    /// The canonical target roots; a single-target job has exactly one entry.
    pub(crate) targets: Vec<String>,
    pub(crate) config_revision: String,
}

#[derive(Serialize, ts_rs::TS)]
#[cfg_attr(feature = "export-types", ts(export))]
#[ts(export_to = "../Dev/typescript/core/types/generated/")]
pub(crate) struct JobDetailDto {
    pub(crate) job_id: String,
    pub(crate) name: String,
    pub(crate) job: syncdash::job::Job,
    /// Present exactly when the transport router routes this job to a peer. Derived here from the
    /// same target phrases the job carries, so no reader downstream re-parses a root phrase: a
    /// string test on the phrase disagrees with `spec::parse` about an upper-case scheme, a spaced
    /// `| mount = /x`, and an empty `|mount=`.
    pub(crate) peer_link: Option<PeerLinkDto>,
    pub(crate) config_revision: String,
}

/// What a peer target declares beyond its own phrase.
#[derive(Serialize, ts_rs::TS)]
#[cfg_attr(feature = "export-types", ts(export))]
#[ts(export_to = "../Dev/typescript/core/types/generated/")]
pub(crate) struct PeerLinkDto {
    /// The local path source-side (pull) operations write through, or `null` for a push-only job.
    /// Null covers both an absent and an empty `|mount=`, because Apply refuses the pull for either.
    pub(crate) pull_mount: Option<String>,
}

#[derive(Serialize, ts_rs::TS)]
#[cfg_attr(feature = "export-types", ts(export))]
#[ts(export_to = "../Dev/typescript/core/types/generated/")]
pub(crate) struct JobSaveDto {
    pub(crate) job_id: String,
    pub(crate) name: String,
    pub(crate) config_revision: String,
    pub(crate) effect: syncdash::job::JobMutationEffect,
    pub(crate) status_delivery_warnings: Vec<String>,
}

#[derive(Serialize, ts_rs::TS)]
#[cfg_attr(feature = "export-types", ts(export))]
#[ts(export_to = "../Dev/typescript/core/types/generated/")]
pub(crate) struct JobRootMutationDto {
    pub(crate) mutation: JobSaveDto,
    pub(crate) source: String,
    pub(crate) targets: Vec<String>,
}

#[derive(Serialize, ts_rs::TS)]
#[cfg_attr(feature = "export-types", ts(export))]
#[ts(export_to = "../Dev/typescript/core/types/generated/")]
pub(crate) struct JobDeleteDto {
    pub(crate) job_id: String,
    pub(crate) name: String,
    pub(crate) config_revision: String,
    pub(crate) effect: syncdash::job::JobMutationEffect,
    pub(crate) status_delivery_warnings: Vec<String>,
}

/// The `schema` recorded in the job file **as it sits on disk**, next to the version this build writes.
/// `get_job` returns the migrated job, so by then the difference is gone — but the editor is showing
/// exclude lines the file does not contain yet, and it has to be able to say so.
/// The two differing means the v1 junk keys were expanded into `exclude` on load.
#[derive(Serialize, ts_rs::TS)]
#[cfg_attr(feature = "export-types", ts(export))]
#[ts(export_to = "../Dev/typescript/core/types/generated/")]
pub(crate) struct JobFileSchemaDto {
    #[ts(type = "number")]
    pub(crate) on_disk: u32,
    #[ts(type = "number")]
    pub(crate) current: u32,
}

#[derive(Serialize, ts_rs::TS)]
#[cfg_attr(feature = "export-types", ts(export))]
#[ts(export_to = "../Dev/typescript/core/types/generated/")]
pub(crate) struct JunkPresetDto {
    pub(crate) id: String,
    pub(crate) label: String,
    pub(crate) hint: String,
    pub(crate) patterns: Vec<String>,
}

#[cfg(feature = "export-types")]
#[test]
fn export_bindings_rigor_presets() {
    use std::fmt::Write;
    use ts_rs::TS;

    let mut body = String::from(concat!(
        "// Generated from syncdash::job::rigor by `npm run gen:types`. Do not edit.\n",
        "import type { RigorSettingsDto } from \"./RigorSettingsDto\";\n\n",
        "export const RIGOR_DEFAULTS: Record<string, RigorSettingsDto> = {\n",
    ));
    for name in syncdash::job::rigor::RIGOR_CHOICES {
        let settings = RigorSettingsDto::from(RigorResolved::from_preset(name));
        let json = serde_json::to_string(&settings).unwrap();
        writeln!(body, "  \"{name}\": {json},").unwrap();
    }
    body.push_str("};\n");

    let path = ts_rs::Config::from_env()
        .out_dir()
        .join(RigorSettingsDto::output_path().unwrap())
        .with_file_name("rigorPresets.ts");
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, body).unwrap();
}
