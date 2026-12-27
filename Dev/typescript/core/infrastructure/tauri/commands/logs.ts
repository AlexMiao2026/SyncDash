import { invoke } from '@tauri-apps/api/core';

import type { ConnectionCheck } from '#core/types/generated/ConnectionCheck.ts';
import type { ConnectionPage } from '#core/types/generated/ConnectionPage.ts';
import type { InspectionTarget } from '#core/types/generated/InspectionTarget.ts';
import type { RecoveryPage } from '#core/types/generated/RecoveryPage.ts';
import type { LatestRunRecord } from '#core/types/generated/LatestRunRecord.ts';
import type { LogArtifactKind } from '#core/types/generated/LogArtifactKind.ts';
import type { StorageReport } from '#core/types/generated/StorageReport.ts';
import type { SharedPage } from '#core/types/generated/SharedPage.ts';
import type { RunRecord } from '#core/types/generated/RunRecord.ts';

export const latestRunRecords = () => invoke<LatestRunRecord[]>('latest_run_records');
export const logRuns = (jobId: string | null) => invoke<RunRecord[]>('log_runs', { jobId });
export const logArtifact = (recordId: string, artifact: LogArtifactKind) =>
  invoke<string[]>('log_artifact', { recordId, artifact });
export const revealLogLocation = (recordId: string | null) =>
  invoke<void>('reveal_log_location', { recordId });

export const recoveryTransfers = (offset: number, check: InspectionTarget | null) =>
  invoke<RecoveryPage>('recovery_transfers', { offset, check });
export const connectionTimeline = (recordId: string, offset: number) =>
  invoke<ConnectionPage>('connection_timeline', { recordId, offset });
export const probeConnections = (target: InspectionTarget) =>
  invoke<ConnectionCheck[]>('probe_connections', { target });
export const sharedHistory = (target: InspectionTarget, offset: number, head: string | null) =>
  invoke<SharedPage>('shared_history', { target, offset, head });

export const inspectStorage = (target: InspectionTarget, keep: number) =>
  invoke<StorageReport>('inspect_storage', { target, keep });
export const maintainHistory = (target: InspectionTarget, keep: number, approval: string) =>
  invoke<void>('maintain_history', { target, keep, approval });
