//! A saved schedule identifies one exact registered target. It never carries
//! an executable plan, credentials, a live Compare ID or a reusable Apply token.
use super::jobs::InspectionTarget;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Serialize, Deserialize, ts_rs::TS)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "export-types", ts(export))]
#[ts(export_to = "../Dev/typescript/core/types/generated/")]
pub(crate) enum QueuePriority {
    Low,
    Normal,
    High,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, ts_rs::TS)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "export-types", ts(export))]
#[ts(export_to = "../Dev/typescript/core/types/generated/")]
pub(crate) enum QueueAction {
    Compare,
    Sync,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize, ts_rs::TS)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "export-types", ts(export))]
#[ts(export_to = "../Dev/typescript/core/types/generated/")]
pub(crate) enum QueueStatus {
    Waiting,
    Running,
    Paused,
    Review,
    Completed,
}

#[derive(Deserialize, ts_rs::TS)]
#[serde(deny_unknown_fields)]
#[cfg_attr(feature = "export-types", ts(export))]
#[ts(export_to = "../Dev/typescript/core/types/generated/")]
pub(crate) struct QueueRequest {
    pub(crate) target: InspectionTarget,
    pub(crate) action: QueueAction,
    pub(crate) priority: QueuePriority,
    pub(crate) delay_minutes: u32,
    pub(crate) repeat_minutes: u32,
}

#[derive(Clone, Serialize, Deserialize, ts_rs::TS)]
#[serde(deny_unknown_fields)]
#[cfg_attr(feature = "export-types", ts(export))]
#[ts(export_to = "../Dev/typescript/core/types/generated/")]
pub(crate) struct QueueEntry {
    pub(crate) id: String,
    pub(crate) version: u32,
    pub(crate) target: InspectionTarget,
    pub(crate) job_name: String,
    pub(crate) action: QueueAction,
    pub(crate) priority: QueuePriority,
    pub(crate) status: QueueStatus,
    #[ts(type = "number")]
    pub(crate) due_ms: u64,
    pub(crate) repeat_minutes: u32,
    pub(crate) detail: String,
}

#[derive(Deserialize, ts_rs::TS)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
#[cfg_attr(feature = "export-types", ts(export))]
#[ts(export_to = "../Dev/typescript/core/types/generated/")]
pub(crate) enum QueueControl {
    Pause,
    Resume,
    RunNow,
    Remove,
    Priority { priority: QueuePriority },
}

#[derive(Serialize, ts_rs::TS)]
#[cfg_attr(feature = "export-types", ts(export))]
#[ts(export_to = "../Dev/typescript/core/types/generated/")]
pub(crate) struct BackgroundStatus {
    pub(crate) available: bool,
    pub(crate) resident: bool,
    pub(crate) login: bool,
    pub(crate) paused: bool,
}

#[derive(Deserialize, ts_rs::TS)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(feature = "export-types", ts(export))]
#[ts(export_to = "../Dev/typescript/core/types/generated/")]
pub(crate) enum BackgroundSetting {
    Resident,
    Login,
    Paused,
}
