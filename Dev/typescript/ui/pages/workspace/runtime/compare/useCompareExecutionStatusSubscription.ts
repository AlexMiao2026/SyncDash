import { useEffect, useRef, type Dispatch } from 'react';
import { reconcileCompareWorkspace } from '#core/infrastructure/tauri/commands/compare.ts';
import type { CompareIdentity } from '#core/types/generated/CompareIdentity.ts';
import { compareResultKey, compareScopeFromIdentity, type CompareWorkspacePreferences } from '#core/application/compare-workspace/compareWorkspaceModel.ts';
import { exactWorkspaceLookupProblem } from '#core/application/compare-workspace/repository/lookup.ts';
import { listenToMainWindowEvent } from '#core/infrastructure/tauri/mainWindow.ts';
import type { CompareScopeExecutionStatusDto } from '#core/types/generated/CompareScopeExecutionStatusDto.ts';
import type { CompareWorkspaceAction } from '#core/application/compare-workspace/compareWorkspaceRepository.ts';
import type { StatusApi } from '#ui/shared/status/useStatus.ts';

export function useCompareExecutionStatusSubscription(options: {
  dispatch: Dispatch<CompareWorkspaceAction>;
  setStatus: StatusApi['setMessage'];
  preferences: CompareWorkspacePreferences;
}) {
  const { dispatch, setStatus } = options;
  const preferences = useRef(options.preferences);
  preferences.current = options.preferences;
  useEffect(() => {
    let disposed = false;
    let stop: (() => void) | undefined;
    async function receive(identity: CompareIdentity) {
      try {
        const lookup = await reconcileCompareWorkspace(identity);
        if (disposed) return;
        const issue = exactWorkspaceLookupProblem(compareScopeFromIdentity(identity), compareResultKey(identity), lookup);
        if (issue) throw new Error(issue);
        if (lookup.status === 'found') {
          dispatch({ type: 'queue_compare_published', snapshot: lookup.workspace, preferences: preferences.current });
        }
      } catch (error) {
        if (!disposed) setStatus('Could not load the queued result. ' + String(error), 'err');
      }
    }
    void listenToMainWindowEvent<CompareIdentity>('queue-compare-ready', ({ payload }) => {
      if (!disposed) void receive(payload);
    }).then(unlisten => {
      if (disposed) unlisten(); else stop = unlisten;
    }).catch(error => {
      if (!disposed) setStatus('Could not subscribe to queued results. ' + String(error), 'err');
    });
    return () => { disposed = true; stop?.(); };
  }, [dispatch, setStatus]);
  useEffect(() => {
    let disposed = false;
    let remove: (() => void) | null = null;
    void listenToMainWindowEvent<CompareScopeExecutionStatusDto>(
      'compare-execution-status',
      ({ payload }) => {
        if (!disposed) dispatch({ type: 'execution_status_received', execution: payload });
      },
    ).then((unlisten) => {
      if (disposed) unlisten(); else remove = unlisten;
    }).catch((error) => {
      if (!disposed) setStatus(`Compare execution-status subscription failed: ${error}`, 'err');
    });
    return () => {
      disposed = true;
      remove?.();
    };
  }, [dispatch, setStatus]);
}
