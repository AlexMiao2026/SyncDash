import type { CompareWorkspacePreferences } from '#core/application/compare-workspace/compareWorkspaceModel.ts';
import { useApplyExecutionController } from '../../runtime/apply/useApplyExecutionController.ts';
import { useCompareExecutionController } from '../../runtime/compare/useCompareExecutionController.ts';
import type { useAutoScanState } from '../../runtime/autoscan/useAutoScanState.ts';
import type { useWorkspaceInteractionSnapshot } from '../../runtime/interaction/useWorkspaceInteractionSnapshot.ts';
import type { useWorkspaceJobState } from '../../runtime/jobs/useWorkspaceJobState.ts';
import type { useWorkspaceReviewState } from '../../runtime/reviews/useWorkspaceReviewState.ts';
import type { useWorkspaceResultViewModel } from '../../view-model/useWorkspaceResultViewModel.ts';
import type { useWorkspaceShell } from './useWorkspaceShell.ts';

interface ExecutionOptions {
  shell: ReturnType<typeof useWorkspaceShell>;
  autoScan: ReturnType<typeof useAutoScanState>;
  jobState: ReturnType<typeof useWorkspaceJobState>;
  reviews: ReturnType<typeof useWorkspaceReviewState>;
  result: ReturnType<typeof useWorkspaceResultViewModel>;
  liveInteractionState: ReturnType<typeof useWorkspaceInteractionSnapshot>;
  workspacePreferences: CompareWorkspacePreferences;
  resetSafetyUi: () => void;
}

// Both controllers share the same selection and review fences. Only Apply receives
// the confirmation state and can submit an approved operation.
export function useWorkspaceExecution({
  shell, autoScan, jobState, reviews, result, liveInteractionState, workspacePreferences, resetSafetyUi,
}: ExecutionOptions) {
  const { busy, setBusy, autoApplyInFlight, dispatchCompareWorkspace } = shell;
  const { setMessage: setStatus } = shell.statusApi;
  const { editor, setLogReload } = shell.panels;
  const { statusRef: autoScanStatusRef, ticketRef: autoScanTicket } = autoScan;
  const {
    selectedJob,
    refreshJobs,
    selectedTargetIndex,
    setSelectedTargetIndex,
    selectionRef,
  } = shell.session;
  const {
    activityRequestId: compareActivityRequestId,
    inFlight: compareInFlight,
    rateByPhase: compareRateByPhase,
    restoreRequestId,
    runFloor: compareRunFloor,
    runId: compareRunId,
    runReady: compareRunReady,
    setActive: setCompareActive,
    setCancelling: setCompareCancelling,
    setStages: setCompareStages,
  } = shell.compareRun;
  const { reconcileWorkspaceJob, refreshLatestRunSummaries } = jobState;
  const {
    selectedCompareWorkspace,
    plan,
    reviewSelection,
    reviewKey,
    currentReviewKeyRef,
    currentCompareReviewKeyRef,
    applyAvailability,
  } = result;
  const {
    applyExecutionRequest,
    applyReview,
    applyReviewRequest,
    applyReviewRequestId,
    compareReview,
    compareReviewFetchRequest,
    compareReviewRequest,
    compareReviewRequestId,
    confirmOpen,
    confirmReviewKey,
    confirmReviewKeyRef,
    dispatchApplyReview,
    dispatchCompareReview,
    resetConfirmation,
    setConfirmOpen,
    setConfirmReviewKey,
  } = reviews;

  const compare = useCompareExecutionController({
    selectedJob,
    busy,
    editor,
    compareReview,
    applyReview,
    confirmOpen,
    selectedTargetIndex,
    workspacePreferences,
    compareActivityRequestId,
    restoreRequestId,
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
  });
  const { requestResultRestore, doCompare } = compare;

  const apply = useApplyExecutionController({
    selectedJob,
    selectedCompareWorkspace,
    plan,
    reviewKey,
    confirmOpen,
    confirmReviewKey,
    applyAvailability,
    applyReview,
    compareReview,
    busy,
    reviewSelection,
    selectedTargetIndex,
    applyReviewRequestIdRef: applyReviewRequestId,
    applyReviewRequestRef: applyReviewRequest,
    applyExecutionRequestRef: applyExecutionRequest,
    currentReviewKeyRef,
    confirmReviewKeyRef,
    compareInFlightRef: compareInFlight,
    autoApplyInFlightRef: autoApplyInFlight,
    compareReviewFetchRequestRef: compareReviewFetchRequest,
    dispatchApplyReview,
    setConfirmReviewKey,
    setConfirmOpen,
    setBusy,
    setLogReload,
    resetConfirmation,
    resetSafetyUi,
    doCompare,
    refreshLatestRunSummaries,
    requestResultRestore,
    setStatus,
  });

  return { compare, apply };
}
