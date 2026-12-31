// Forget must clear every reference, including authority, AutoScan cursors and dismissals.
// Publication and lookup assume all remaining keys resolve.

import type {
  CompareResultKey,
  CompareScopeWorkspace,
  CompareWorkspaceRepository,
} from '../compareWorkspaceModel.ts';

function forgetWithinScope(
  scope: CompareScopeWorkspace,
  resultKey: CompareResultKey,
): CompareScopeWorkspace {
  const activeForgotten = scope.active?.key === resultKey;
  const candidateForgotten = scope.candidate?.workspace.key === resultKey;
  const dismissalForgotten = scope.dismissedCandidateKey === resultKey;
  const cursorForgotten = scope.latestAutoScanPublication?.resultKey === resultKey;
  const executionForgotten = scope.execution?.status === 'fresh'
    && scope.execution.owner.identity.result_id === resultKey;
  if (!activeForgotten
    && !candidateForgotten
    && !dismissalForgotten
    && !cursorForgotten
    && !executionForgotten) return scope;

  // Promote the candidate when its active alternative disappears.
  return {
    ...scope,
    active: activeForgotten ? scope.candidate?.workspace ?? null : scope.active,
    candidate: activeForgotten || candidateForgotten ? null : scope.candidate,
    dismissedCandidateKey: dismissalForgotten ? null : scope.dismissedCandidateKey,
    latestAutoScanPublication: cursorForgotten ? null : scope.latestAutoScanPublication,
    execution: executionForgotten ? null : scope.execution,
  };
}

export function forgetRetainedResult(
  repository: CompareWorkspaceRepository,
  resultKey: CompareResultKey,
): CompareWorkspaceRepository {
  let changed = false;
  const scopes = repository.scopes.map((scope) => {
    const next = forgetWithinScope(scope, resultKey);
    if (next !== scope) changed = true;
    return next;
  });
  return changed ? { scopes } : repository;
}
