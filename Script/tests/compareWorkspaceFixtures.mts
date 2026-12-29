import { createHash } from 'node:crypto';
import { compareScopeFromIdentity } from '#core/application/compare-workspace/compareWorkspaceModel.ts';
import type {
  CompareResultKey,
  CompareWorkspace,
  CompareWorkspaceRepository,
} from '#core/application/compare-workspace/compareWorkspaceModel.ts';
import { reduceCompareWorkspaces } from '#core/application/compare-workspace/compareWorkspaceRepository.ts';
import type { CompareWorkspaceAction } from '#core/application/compare-workspace/compareWorkspaceRepository.ts';
import type { PlanDto, PlanOperation } from '#core/domain/compare/plan.ts';
import type { CompareIdentity } from '#core/types/generated/CompareIdentity.ts';
import type { CompareOwner } from '#core/types/generated/CompareOwner.ts';
import type { CompareScopeDto } from '#core/types/generated/CompareScopeDto.ts';
import type { CompareScopeExecutionStatusDto } from '#core/types/generated/CompareScopeExecutionStatusDto.ts';
import type { CompareWorkspaceLookupDto } from '#core/types/generated/CompareWorkspaceLookupDto.ts';
import type { CompareWorkspaceSnapshotDto } from '#core/types/generated/CompareWorkspaceSnapshotDto.ts';
import type { IdenticalRow } from '#core/types/generated/IdenticalRow.ts';
import type { JobDto } from '#core/types/generated/JobDto.ts';

export function identity(jobId: string, targetIndex: number, configRevision: string, compareRunId: number): CompareIdentity {
  const resultId = createHash('sha256')
    .update(JSON.stringify([jobId, targetIndex, configRevision, compareRunId]))
    .digest('hex')
    .slice(0, 32);
  return {
    result_id: resultId,
    job_id: jobId,
    target_index: targetIndex,
    config_revision: configRevision,
    compare_run_id: compareRunId,
  };
}

export function owner(
  jobId: string,
  targetIndex: number,
  configRevision: string,
  compareRunId: number,
  jobName = jobId,
): CompareOwner {
  return { identity: identity(jobId, targetIndex, configRevision, compareRunId), job_name: jobName };
}

export function operation(action: PlanOperation['action'], path: string): PlanOperation {
  return {
    side: 'target',
    action,
    path,
    size: 128,
    mtime_ms: 1_700_000_000_000,
    reason: `${action} fixture`,
  };
}

export function plan(
  resultOwner: CompareOwner,
  operations: PlanOperation[] = [
    operation('copy', 'docs/a.txt'),
    operation('conflict', 'docs/conflict.txt'),
    operation('delete', 'archive/old.txt'),
  ],
): PlanDto {
  return {
    owner: resultOwner,
    header: {
      schema: 1,
      kind: 'compare',
      mode: 'mirror',
      generated_at_ms: 1_700_000_000_000,
      source_root: '/source',
      source_host: 'source',
      target_root: '/target',
      target_host: 'target',
      op_count: operations.length,
      conflict_count: operations.filter((entry) => entry.action === 'conflict').length,
      source_entries: 3,
      target_entries: 3,
      source_excluded: 0,
      target_excluded: 0,
      source_walk_errors: 0,
      target_walk_errors: 0,
      source_walk_err_samples: [],
      target_walk_err_samples: [],
      source_icloud_stubs: 0,
      target_icloud_stubs: 0,
      source_icloud_stub_samples: [],
      target_icloud_stub_samples: [],
      source_unread_paths: [],
      target_unread_paths: [],
      source_unread_entries: 0,
      target_unread_entries: 0,
    },
    ops: operations,
    metas: operations.map(() => null),
    identical_count: 4,
    identical_bytes: 512,
    mtime_window_ms: 2000,
  };
}

export function scope(jobId: string, targetIndex: number, configRevision: string): CompareScopeDto {
  return { job_id: jobId, target_index: targetIndex, config_revision: configRevision };
}

export function workspaceByResultKey(
  repository: CompareWorkspaceRepository,
  resultKey: CompareResultKey,
): CompareWorkspace | null {
  for (const scopeWorkspace of repository.scopes) {
    if (scopeWorkspace.active?.key === resultKey) return scopeWorkspace.active;
    if (scopeWorkspace.candidate?.workspace.key === resultKey) {
      return scopeWorkspace.candidate.workspace;
    }
  }
  return null;
}

export function fresh(
  resultPlan: PlanDto,
  verificationEpoch: number,
): Extract<CompareScopeExecutionStatusDto, { status: 'fresh' }> {
  return {
    status: 'fresh',
    scope: compareScopeFromIdentity(resultPlan.owner.identity),
    attempt: {
      verification_epoch: verificationEpoch,
      compare_run_id: resultPlan.owner.identity.compare_run_id,
    },
    owner: resultPlan.owner,
  };
}

export function snapshot(
  resultPlan: PlanDto,
  executionStatus: CompareScopeExecutionStatusDto = fresh(resultPlan, resultPlan.owner.identity.compare_run_id),
): CompareWorkspaceSnapshotDto {
  return { plan: resultPlan, execution_status: executionStatus };
}

export function found(resultSnapshot: CompareWorkspaceSnapshotDto): CompareWorkspaceLookupDto {
  return { status: 'found', workspace: resultSnapshot };
}

export function missing(
  resultScope: CompareScopeDto,
  executionStatus: CompareScopeExecutionStatusDto = { status: 'unavailable', scope: resultScope },
): CompareWorkspaceLookupDto {
  return { status: 'missing', execution_status: executionStatus };
}

export function job(jobId: string, configRevision: string, targets = ['/target'], name = jobId): JobDto {
  return { job_id: jobId, config_revision: configRevision, targets, name } as JobDto;
}

export function dispatch(
  repository: CompareWorkspaceRepository,
  ...actions: CompareWorkspaceAction[]
): CompareWorkspaceRepository {
  return actions.reduce(reduceCompareWorkspaces, repository);
}

export function publish(
  repository: CompareWorkspaceRepository,
  resultPlan: PlanDto,
  verificationEpoch = resultPlan.owner.identity.compare_run_id,
): CompareWorkspaceRepository {
  return reduceCompareWorkspaces(repository, {
    type: 'manual_compare_published',
    snapshot: snapshot(resultPlan, fresh(resultPlan, verificationEpoch)),
  });
}

export function identicalRow(path: string): IdenticalRow {
  return { path, size: 64, source_mtime_ms: 10, target_mtime_ms: 10, mtime_outside_window: false };
}
