import { useCompareResultRestore, type RestoreOptions } from './useCompareResultRestore.ts';
import { useCallback } from 'react';
import type { Dispatch, MutableRefObject, SetStateAction } from 'react';
import * as compareIpc from '#core/infrastructure/tauri/commands/compare.ts';
import * as operationsIpc from '#core/infrastructure/tauri/commands/operations.ts';
import { monitorOwnsAutoScanTicket } from '#core/application/autoscan/autoscan.ts';
import type { AutoScanTicket } from '#core/application/autoscan/autoscan.ts';
import {
  compareScopeForJob,
  compareScopeKey,
} from '#core/application/compare-workspace/compareWorkspaceModel.ts';
import {
  compareReviewKey,
  directAuthorization,
  operationReviewPending,
  ownsOperationReviewRequest,
} from '#core/application/operations/operationReview.ts';
import type {
  OperationReviewAction,
  OperationReviewState,
  ReviewRequestFence,
} from '#core/application/operations/operationReview.ts';
import { compareLaunchBlocked } from '#core/application/safety/executionSafety.ts';
import type { ExecutionInteractionState } from '#core/application/safety/executionSafety.ts';
import type { CompareStage } from '#core/domain/compare/compareProgress.ts';
import type { AutoScanStatusDto } from '#core/types/generated/AutoScanStatusDto.ts';
import type { JobDto } from '#core/types/generated/JobDto.ts';
import {
  snapshotJobIdentity,
} from '../../model/workspacePageModel.ts';
import type {
  CompareActivityRequest,
  CompareCompletion,
  JobIdentitySnapshot,
} from '../../model/workspacePageModel.ts';

interface CompareExecutionControllerOptions extends RestoreOptions {
  selectedJob: JobDto | null;
  busy: boolean;
  editor: { name: string | null; focusGroup?: string } | null;
  compareReview: OperationReviewState;
  applyReview: OperationReviewState;
  confirmOpen: boolean;
  selectedTargetIndex: number;
  compareActivityRequestId: MutableRefObject<number>;
  liveInteractionState: MutableRefObject<ExecutionInteractionState>;
  compareInFlight: MutableRefObject<boolean>;
  autoApplyInFlight: MutableRefObject<boolean>;
  autoScanStatusRef: MutableRefObject<AutoScanStatusDto | null>;
  autoScanTicket: MutableRefObject<AutoScanTicket | null>;
  applyExecutionRequest: MutableRefObject<ReviewRequestFence | null>;
  applyReviewRequest: MutableRefObject<ReviewRequestFence | null>;
  compareReviewRequest: MutableRefObject<ReviewRequestFence | null>;
  compareReviewFetchRequest: MutableRefObject<ReviewRequestFence | null>;
  compareReviewRequestId: MutableRefObject<number>;
  currentCompareReviewKeyRef: MutableRefObject<string | null>;
  compareRateByPhase: MutableRefObject<Map<string, {
    timestampMs: number;
    bytesDone: number;
    smoothedRate: number;
  }>>;
  compareRunId: MutableRefObject<number>;
  compareRunFloor: MutableRefObject<number>;
  compareRunReady: MutableRefObject<boolean>;
  dispatchCompareReview: Dispatch<OperationReviewAction>;
  setSelectedTargetIndex: Dispatch<SetStateAction<number>>;
  setBusy: Dispatch<SetStateAction<boolean>>;
  setCompareStages: Dispatch<SetStateAction<CompareStage[]>>;
  setCompareCancelling: Dispatch<SetStateAction<boolean>>;
  setCompareActive: Dispatch<SetStateAction<boolean>>;
  resetSafetyUi: () => void;
}

export function useCompareExecutionController(options: CompareExecutionControllerOptions) {
  const {
    selectedJob,
    busy,
    editor,
    compareReview,
    applyReview,
    confirmOpen,
    selectedTargetIndex,
    workspacePreferences,
    compareActivityRequestId,
    selectionRef,
    liveInteractionState,
    compareInFlight,
    autoApplyInFlight,
    autoScanStatusRef,
    autoScanTicket,
    applyExecutionRequest,
    applyReviewRequest,
    compareReviewRequest,
    compareReviewFetchRequest,
    compareReviewRequestId,
    currentCompareReviewKeyRef,
    compareRateByPhase,
    compareRunId,
    compareRunFloor,
    compareRunReady,
    dispatchCompareWorkspace,
    dispatchCompareReview,
    setSelectedTargetIndex,
    setBusy,
    setCompareStages,
    setCompareCancelling,
    setCompareActive,
    refreshJobs,
    reconcileWorkspaceJob,
    resetSafetyUi,
    setStatus,
  } = options;

  const beginCompareActivity = useCallback((
    comparedJob: JobIdentitySnapshot,
    targetIndex: number,
    origin: { kind: 'interactive' } | { kind: 'auto_scan'; generation: number; ticketId: number },
  ): CompareActivityRequest => {
    const requestId = compareActivityRequestId.current + 1;
    compareActivityRequestId.current = requestId;
    const scope = {
      job_id: comparedJob.jobId,
      target_index: targetIndex,
      config_revision: comparedJob.configRevision,
    };
    dispatchCompareWorkspace({ type: 'compare_activity_started', scope, requestId, origin });
    return { scope, requestId };
  }, []);

  const failCompareActivity = useCallback((activity: CompareActivityRequest, error: string) => {
    dispatchCompareWorkspace({
      type: 'compare_activity_failed',
      scopeKey: compareScopeKey(activity.scope),
      requestId: activity.requestId,
      error,
    });
  }, []);

  const requestResultRestore = useCompareResultRestore(options);

  const runAuthorizedCompare = useCallback(async (
    authorizationToken: string,
    comparedJob: JobIdentitySnapshot,
    targetIndex: number,
    autoTicket?: AutoScanTicket,
    prestartedActivity?: CompareActivityRequest,
  ): Promise<CompareCompletion | null> => {
    const interaction = liveInteractionState.current;
    if (compareLaunchBlocked(interaction)
      || compareInFlight.current
      || autoApplyInFlight.current) {
      if (prestartedActivity) failCompareActivity(prestartedActivity, 'Another interaction took ownership before Compare launched');
      return null;
    }
    if (autoTicket && (
      !monitorOwnsAutoScanTicket(autoScanStatusRef.current, autoScanTicket.current, autoTicket)
      || applyExecutionRequest.current !== null
      || applyReviewRequest.current !== null
      || compareReviewRequest.current !== null
      || interaction.confirmationOpen
      || interaction.reviewPending
    )) {
      if (prestartedActivity) failCompareActivity(prestartedActivity, 'The AutoScan ticket lost execution ownership before Compare launched');
      return null;
    }
    if (!autoTicket) autoScanTicket.current = null;
    const showProgress = !autoTicket;
    const activity = prestartedActivity ?? beginCompareActivity(
      comparedJob,
      targetIndex,
      autoTicket
        ? { kind: 'auto_scan', generation: autoTicket.generation, ticketId: autoTicket.ticketId }
        : { kind: 'interactive' },
    );
    compareInFlight.current = true;
    const name = comparedJob.name;
    if (!autoTicket) resetSafetyUi();
    if (!autoTicket) setBusy(true);
    setStatus(`${autoTicket ? 'AutoScan is comparing' : 'Comparing'} '${name}'…`);
    if (showProgress) setCompareStages([]);
    compareRateByPhase.current.clear();
    if (showProgress) setCompareCancelling(false);
    compareRunFloor.current = compareRunId.current;
    compareRunReady.current = false;
    if (showProgress) setCompareActive(true);
    try {
      const snapshot = await compareIpc.compareJob(authorizationToken);
      const comparedPlan = snapshot.plan;
      dispatchCompareWorkspace(autoTicket
        ? {
          type: 'autoscan_compare_published',
          snapshot,
          generation: autoTicket.generation,
          ticketId: autoTicket.ticketId,
          preferences: workspacePreferences,
        }
        : { type: 'manual_compare_published', snapshot, preferences: workspacePreferences });
      // A job file can be edited outside the app while it is open. Compare used the authoritative
      // file, so refresh the list row before deciding whether the returned owner belongs on screen.
      // Snapshot first: refreshJobs may commit the new row (or null) before this continuation runs,
      // and then the ref no longer tells us that the selected job changed underneath this compare.
      const selectedBeforeRefresh = selectionRef.current;
      let refreshedJob: JobDto | null = null;
      let refreshProblem: unknown = null;
      try {
        const list = await refreshJobs();
        refreshedJob = list.find((job) => job.job_id === comparedPlan.owner.identity.job_id) ?? null;
        reconcileWorkspaceJob({
          jobId: comparedPlan.owner.identity.job_id,
          name: comparedPlan.owner.job_name,
          configRevision: comparedPlan.owner.identity.config_revision,
        }, refreshedJob);
      } catch (error) {
        refreshProblem = error;
      }
      const selected = selectionRef.current;
      const selectedJob = selected.job?.job_id === comparedPlan.owner.identity.job_id && !refreshProblem
        ? refreshedJob
        : selected.job;
      if (selectedBeforeRefresh.job?.job_id === comparedPlan.owner.identity.job_id && !refreshProblem) {
        if (!refreshedJob) {
          setSelectedTargetIndex(0);
        } else if (selectedBeforeRefresh.job.config_revision !== refreshedJob.config_revision) {
          resetSafetyUi();
        }
      }
      const resultBelongsToSelection = !!selectedJob
        && comparedPlan.owner.identity.job_id === selectedJob.job_id
        && comparedPlan.owner.identity.config_revision === selectedJob.config_revision
        && comparedPlan.owner.identity.target_index === selected.targetIndex;
      if (resultBelongsToSelection) {
        setStatus(
          comparedPlan.ops.length === 0
            ? comparedPlan.header.shared_history?.repair
              ? 'Files match. Open Log → Storage to repair shared history.'
              : 'No differences in the compared scope'
            : `${comparedPlan.ops.length} items · ${comparedPlan.header.conflict_count} conflicts`,
          comparedPlan.header.conflict_count > 0 ? 'err' : '',
        );
      } else if (refreshProblem) {
        setStatus(`Compare finished for '${name}', but the refreshed job identity could not be read: ${refreshProblem}`, 'err');
      } else if (autoTicket) {
        setStatus(
          comparedPlan.ops.length === 0
            ? `AutoScan finished for '${name}' — no differences in the compared scope; result retained`
            : `AutoScan finished for '${name}' — ${comparedPlan.ops.length} differences retained for review`,
          comparedPlan.header.conflict_count > 0 ? 'err' : '',
        );
      } else {
        setStatus(`Compare finished for '${name}', but its job or target changed — the result was not attached to the current view`, 'err');
      }
      dispatchCompareWorkspace({
        type: 'compare_activity_finished',
        scopeKey: compareScopeKey(activity.scope),
        requestId: activity.requestId,
      });
      return { plan: comparedPlan };
    } catch (error) {
      const cancelled = String(error) === 'cancelled';
      let suffix = '';
      let refreshProblem: unknown = null;
      try {
        // Compare reads the job file directly. If that read failed because the file was edited,
        // removed, or had its targets changed outside the app, refresh even on failure so the
        // stale list row cannot trap every subsequent attempt on the same invalid selection.
        const selected = selectionRef.current;
        const list = await refreshJobs();
        const refreshedJob = list.find((job) => job.job_id === comparedJob.jobId) ?? null;
        reconcileWorkspaceJob(comparedJob, refreshedJob);
        if (selected.job?.job_id === comparedJob.jobId) {
          if (!refreshedJob) {
            setSelectedTargetIndex(0);
            suffix = ` · '${name}' is no longer a registered job`;
          } else if (selected.job.config_revision !== refreshedJob.config_revision) {
            resetSafetyUi();
            suffix = ' · refreshed the changed job configuration';
          }
        }
      } catch (refreshError) {
        refreshProblem = refreshError;
      }
      const base = cancelled ? 'Compare cancelled' : `${autoTicket ? 'AutoScan Compare' : 'Compare'} failed: ${error}`;
      if (refreshProblem) suffix = ` · job-list refresh failed: ${refreshProblem}`;
      failCompareActivity(activity, String(error));
      setStatus(`${base}${suffix}`, cancelled && !refreshProblem ? '' : 'err');
      return null;
    } finally {
      if (showProgress) setCompareActive(false);
      if (!autoTicket) setBusy(false);
      compareRunReady.current = false;
      compareInFlight.current = false;
    }
  }, [beginCompareActivity, failCompareActivity, refreshJobs, reconcileWorkspaceJob, resetSafetyUi, setStatus, workspacePreferences]);

  const doCompare = useCallback(async (autoTicket?: AutoScanTicket): Promise<CompareCompletion | null> => {
    if (busy || editor || compareInFlight.current || applyExecutionRequest.current || autoApplyInFlight.current) return null;
    if (!autoTicket && !selectedJob) return null;
    if (!autoTicket && autoScanTicket.current !== null) {
      setStatus('Compare is unavailable while AutoScan owns a verification ticket', 'err');
      return null;
    }
    if (!autoTicket && (applyReviewRequest.current || compareReviewRequest.current)) return null;
    if (!autoTicket && operationReviewPending(compareReview)) return null;
    if (autoTicket && (
      !monitorOwnsAutoScanTicket(autoScanStatusRef.current, autoScanTicket.current, autoTicket)
      || applyReviewRequest.current !== null
      || compareReviewRequest.current !== null
      || confirmOpen
      || operationReviewPending(compareReview)
      || operationReviewPending(applyReview)
    )) return null;

    const comparedJob: JobIdentitySnapshot = autoTicket
      ? { jobId: autoTicket.jobId, name: autoTicket.jobName, configRevision: autoTicket.configRevision }
      : snapshotJobIdentity(selectedJob!);
    const targetIndex = autoTicket?.targetIndex ?? selectedTargetIndex;
    const key = compareReviewKey(comparedJob.jobId, comparedJob.configRevision, targetIndex);

    if (autoTicket) {
      const activity = beginCompareActivity(comparedJob, targetIndex, {
        kind: 'auto_scan',
        generation: autoTicket.generation,
        ticketId: autoTicket.ticketId,
      });
      setStatus(`AutoScan is reviewing Compare authorization for '${comparedJob.name}'…`);
      try {
        const review = await operationsIpc.reviewCompare(comparedJob.jobId, targetIndex, {
          generation: autoTicket.generation,
          ticket_id: autoTicket.ticketId,
        });
        const stillOwned = monitorOwnsAutoScanTicket(
          autoScanStatusRef.current,
          autoScanTicket.current,
          autoTicket,
        );
        if (!stillOwned) {
          failCompareActivity(activity, 'The AutoScan ticket was superseded during authorization review');
          return null;
        }
        const authorization = directAuthorization(review);
        if (!authorization) {
          setStatus(
            review.status === 'direct_authorized'
              ? `AutoScan paused: the direct Compare review for '${comparedJob.name}' was internally inconsistent`
              : `AutoScan paused: Compare requires an exact interactive authorization for '${comparedJob.name}'`,
            'err',
          );
          failCompareActivity(activity, 'Interactive Compare authorization is required');
          return null;
        }
        return runAuthorizedCompare(
          authorization.authorization_token,
          comparedJob,
          targetIndex,
          autoTicket,
          activity,
        );
      } catch (error) {
        failCompareActivity(activity, String(error));
        setStatus(`AutoScan could not review Compare authorization: ${error}`, 'err');
        return null;
      }
    }

    if (compareReviewFetchRequest.current?.key === key) return null;

    const request: ReviewRequestFence = {
      key,
      requestId: compareReviewRequestId.current + 1,
    };
    compareReviewRequestId.current = request.requestId;
    compareReviewRequest.current = request;
    compareReviewFetchRequest.current = request;
    dispatchCompareReview({ type: 'begin', request });
    setStatus(`Reviewing Compare authorization for '${comparedJob.name}'…`);
    try {
      const review = await operationsIpc.reviewCompare(comparedJob.jobId, targetIndex);
      if (!ownsOperationReviewRequest(compareReviewRequest.current, request, currentCompareReviewKeyRef.current)) {
        return null;
      }
      if (review.status === 'interactive_apply_confirmation_required') {
        const error = 'The Compare review returned an Apply approval challenge and was rejected';
        dispatchCompareReview({ type: 'failed', request, error });
        setStatus(error, 'err');
        return null;
      }
      const authorization = directAuthorization(review);
      if (review.status === 'direct_authorized' && !authorization) {
        const error = 'The direct Compare review contradicted its capability report and was rejected';
        dispatchCompareReview({ type: 'failed', request, error });
        setStatus(error, 'err');
        return null;
      }
      dispatchCompareReview({ type: 'resolved', request, review });
      if (authorization) {
        return runAuthorizedCompare(
          authorization.authorization_token,
          comparedJob,
          targetIndex,
        );
      }
      if (review.status === 'blocked') {
        setStatus(`Compare is blocked for '${comparedJob.name}' — review the required fixes`, 'err');
      }
      return null;
    } catch (error) {
      if (!ownsOperationReviewRequest(compareReviewRequest.current, request, currentCompareReviewKeyRef.current)) {
        return null;
      }
      dispatchCompareReview({ type: 'failed', request, error: String(error) });
      setStatus(`Compare authorization review failed: ${error}`, 'err');
      return null;
    } finally {
      if (compareReviewFetchRequest.current?.requestId === request.requestId
        && compareReviewFetchRequest.current.key === request.key) {
        compareReviewFetchRequest.current = null;
      }
    }
  }, [selectedJob, busy, editor, compareReview, applyReview, confirmOpen, selectedTargetIndex, beginCompareActivity, failCompareActivity, runAuthorizedCompare, setStatus]);

  return { requestResultRestore, doCompare };
}
