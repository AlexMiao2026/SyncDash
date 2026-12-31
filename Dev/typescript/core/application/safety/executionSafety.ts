export type RootEditKeyAction = 'commit' | 'revert' | null;

export function rootEditKeyAction(key: string): RootEditKeyAction {
  if (key === 'Enter') return 'commit';
  if (key === 'Escape') return 'revert';
  return null;
}

export interface ExecutionInteractionState {
  busy: boolean;
  editorOpen: boolean;
  settingsOpen: boolean;
  confirmationOpen: boolean;
  candidateAdoptionOpen: boolean;
  rootDraftOpen: boolean;
  rootSwapOpen: boolean;
  contextMenuOpen: boolean;
  reviewPending: boolean;
}

export function interactionBlocksUnattendedWrite(state: ExecutionInteractionState): boolean {
  return state.busy
    || interactionConflictsWithReservedWrite(state);
}

export function interactionConflictsWithReservedWrite(state: ExecutionInteractionState): boolean {
  return state.editorOpen
    || state.settingsOpen
    || state.confirmationOpen
    || state.candidateAdoptionOpen
    || state.rootDraftOpen
    || state.rootSwapOpen
    || state.contextMenuOpen
    || state.reviewPending;
}

/**
 * A launching review is still pending. Only unattended callers must reject reviewPending.
 * The hook owns the mutable Compare and AutoApply in-flight guards.
 */
export function compareLaunchBlocked(state: ExecutionInteractionState): boolean {
  return state.busy
    || state.editorOpen
    || state.settingsOpen
    || state.confirmationOpen
    || state.candidateAdoptionOpen
    || state.rootDraftOpen
    || state.rootSwapOpen
    || state.contextMenuOpen;
}

/** The open draft owns this save. A pending review still conflicts with it. */
export function rootSaveBlocked(state: ExecutionInteractionState): boolean {
  return state.busy
    || state.editorOpen
    || state.settingsOpen
    || state.confirmationOpen
    || state.candidateAdoptionOpen
    || state.rootSwapOpen
    || state.contextMenuOpen
    || state.reviewPending;
}
