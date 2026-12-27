import { exactWorkspaceLookupProblem, scopeWorkspaceLookupProblem } from '#core/application/compare-workspace/repository/lookup.ts';
import { useCallback } from 'react';
import type { Dispatch, MutableRefObject } from 'react';
import * as compareIpc from '#core/infrastructure/tauri/commands/compare.ts';
import {
  activeWorkspace,
  compareScopeForJob,
  compareScopeKey,
} from '#core/application/compare-workspace/compareWorkspaceModel.ts';
import type { CompareWorkspacePreferences } from '#core/application/compare-workspace/compareWorkspaceModel.ts';
import type { CompareWorkspaceAction } from '#core/application/compare-workspace/compareWorkspaceRepository.ts';
import type { JobDto } from '#core/types/generated/JobDto.ts';
import type { StatusApi } from '#ui/shared/status/useStatus.ts';
import {
  snapshotJobIdentity,
} from '../../model/workspacePageModel.ts';
import type { JobIdentitySnapshot } from '../../model/workspacePageModel.ts';

export interface RestoreOptions {
  workspacePreferences: CompareWorkspacePreferences;
  restoreRequestId: MutableRefObject<number>;
  selectionRef: MutableRefObject<{ job: JobDto | null; targetIndex: number }>;
  dispatchCompareWorkspace: Dispatch<CompareWorkspaceAction>;
  refreshJobs: () => Promise<JobDto[]>;
  reconcileWorkspaceJob: (previous: JobIdentitySnapshot, refreshedJob: JobDto | null) => void;
  setStatus: StatusApi['setMessage'];
}

export function useCompareResultRestore({
  workspacePreferences, restoreRequestId, selectionRef, dispatchCompareWorkspace,
  refreshJobs, reconcileWorkspaceJob, setStatus,
}: RestoreOptions) {
  return useCallback((
    job: JobDto,
    targetIndex: number,
    retained: ReturnType<typeof activeWorkspace>,
    announce = true,
  ) => {
    const requestId = restoreRequestId.current + 1;
    restoreRequestId.current = requestId;
    const scope = compareScopeForJob(job, targetIndex);
    const scopeKey = compareScopeKey(scope);
    const selectionStillOwnsScope = () => {
      const selected = selectionRef.current;
      return !!selected.job
        && compareScopeKey(compareScopeForJob(selected.job, selected.targetIndex)) === scopeKey;
    };
    if (!retained) {
      dispatchCompareWorkspace({ type: 'scope_restore_started', scope, requestId });
      void compareIpc.restoreCompare(job.job_id, targetIndex, job.config_revision).then((lookup) => {
        dispatchCompareWorkspace({
          type: 'scope_restore_completed',
          scopeKey,
          requestId,
          lookup,
          preferences: workspacePreferences,
        });
        const lookupProblem = scopeWorkspaceLookupProblem(scope, lookup);
        if (announce && selectionStillOwnsScope() && lookupProblem) {
          setStatus(`Could not restore '${job.name}': ${lookupProblem}`, 'err');
        } else if (announce && selectionStillOwnsScope()) {
          setStatus(lookup.status === 'found'
            ? `${job.name} · restored ${lookup.workspace.plan.ops.length} compare items`
            : `${job.name} · no retained result — Compare to create one`);
        }
      }).catch(async (error) => {
        dispatchCompareWorkspace({ type: 'scope_restore_failed', scopeKey, requestId, error: String(error) });
        const requestOwnedSelection = selectionStillOwnsScope();
        let refreshFailure: unknown = null;
        try {
          const list = await refreshJobs();
          const refreshed = list.find((candidate) => candidate.job_id === job.job_id) ?? null;
          reconcileWorkspaceJob(snapshotJobIdentity(job), refreshed);
        } catch (refreshError) {
          refreshFailure = refreshError;
        }
        if (announce && requestOwnedSelection) {
          setStatus(
            `Could not restore '${job.name}' result: ${error}`
              + (refreshFailure ? ` · job-list refresh failed: ${refreshFailure}` : ' · refreshed the job registry'),
            'err',
          );
        }
      });
      return;
    }
    dispatchCompareWorkspace({ type: 'scope_touched', scope });
    dispatchCompareWorkspace({ type: 'workspace_lookup_started', workspace: retained, requestId });
    void compareIpc.reconcileCompareWorkspace(retained.identity).then((lookup) => {
      dispatchCompareWorkspace({
        type: 'workspace_lookup_completed',
        resultKey: retained.key,
        requestId,
        lookup,
      });
      if (announce && selectionStillOwnsScope()) {
        const lookupProblem = exactWorkspaceLookupProblem(scope, retained.key, lookup);
        if (lookupProblem) {
          setStatus(`Could not confirm '${job.name}': ${lookupProblem}`, 'err');
        } else if (lookup.status === 'missing') {
          setStatus(`${job.name} · retained result missing — Compare again`, 'err');
        }
      }
    }).catch((error) => {
      dispatchCompareWorkspace({
        type: 'workspace_lookup_failed',
        resultKey: retained.key,
        requestId,
        error: String(error),
      });
      if (announce && selectionStillOwnsScope()) {
        setStatus(`Could not confirm '${job.name}' result: ${error}`, 'err');
      }
    });
  }, [reconcileWorkspaceJob, refreshJobs, setStatus, workspacePreferences]);
}
