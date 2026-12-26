import { useCallback } from 'react';
import type { Dispatch, SetStateAction } from 'react';
import type {
  CompareResultView,
  CompareWorkspace,
  CompareWorkspacePreferences,
} from '#core/application/compare-workspace/compareWorkspaceModel.ts';
import type { CompareWorkspaceAction } from '#core/application/compare-workspace/compareWorkspaceRepository.ts';
import type { AdvancedScopeFilter } from '#core/domain/compare/runScope.ts';
import { EMPTY_ADVANCED_SCOPE_FILTER } from '#core/domain/compare/runScope.ts';
import type { ResultType } from '#core/domain/compare/plan.ts';
import { EMPTY_PATH_SET, EMPTY_RESULT_TYPES } from '../../model/workspacePageModel.ts';

interface RunScopeActionsOptions {
  workspace: CompareWorkspace | null;
  preferences: CompareWorkspacePreferences;
  panelCollapsed: boolean;
  grouped: boolean;
  pathMode: CompareWorkspacePreferences['pathMode'];
  anyCollapsed: boolean;
  folderPathsInLayout: readonly string[];
  dispatch: Dispatch<CompareWorkspaceAction>;
  setPreferences: Dispatch<SetStateAction<CompareWorkspacePreferences>>;
  persistPreferences: (preferences: CompareWorkspacePreferences) => void;
  setAdvancedFiltersAnchor: Dispatch<SetStateAction<DOMRect | null>>;
  changeSearchDraft: (query: string) => void;
  applyAdvancedFilter: (filter: AdvancedScopeFilter) => void;
}

export function useRunScopeActions({
  workspace,
  preferences,
  panelCollapsed,
  grouped,
  pathMode,
  anyCollapsed,
  folderPathsInLayout,
  dispatch,
  setPreferences,
  persistPreferences,
  setAdvancedFiltersAnchor,
  changeSearchDraft,
  applyAdvancedFilter,
}: RunScopeActionsOptions) {
  const resultKey = workspace?.key;
  const clearAdvancedFilters = useCallback(() => {
    applyAdvancedFilter({ ...EMPTY_ADVANCED_SCOPE_FILTER, masks: [] });
    setAdvancedFiltersAnchor(null);
  }, [applyAdvancedFilter, setAdvancedFiltersAnchor]);

  const clearRunScope = useCallback(() => {
    if (resultKey) {
      changeSearchDraft('');
      dispatch({
        type: 'selected_result_types_changed',
        resultKey,
        resultTypes: EMPTY_RESULT_TYPES,
      });
      dispatch({ type: 'folder_scope_changed', resultKey, folderScope: null });
      applyAdvancedFilter({ ...EMPTY_ADVANCED_SCOPE_FILTER, masks: [] });
    }
    setAdvancedFiltersAnchor(null);
  }, [applyAdvancedFilter, changeSearchDraft, dispatch, setAdvancedFiltersAnchor, resultKey]);

  const changeSelectedResultTypes = useCallback((resultTypes: ReadonlySet<ResultType>) => {
    if (!resultKey) return;
    dispatch({ type: 'selected_result_types_changed', resultKey, resultTypes });
  }, [dispatch, resultKey]);

  const changeFolderScope = useCallback((folderScope: string | null) => {
    if (!resultKey) return;
    dispatch({ type: 'folder_scope_changed', resultKey, folderScope });
  }, [dispatch, resultKey]);

  const togglePanel = useCallback(() => {
    if (!resultKey) return;
    const collapsed = !panelCollapsed;
    dispatch({ type: 'scope_panel_collapsed_changed', resultKey, collapsed });
    const nextPreferences = { ...preferences, scopePanelCollapsed: collapsed };
    setPreferences(nextPreferences);
    persistPreferences(nextPreferences);
  }, [dispatch, panelCollapsed, persistPreferences, preferences, setPreferences, resultKey]);

  const toggleExpandedFolder = useCallback((folderPath: string) => {
    if (!resultKey) return;
    dispatch({ type: 'scope_folder_expansion_toggled', resultKey, folderPath });
  }, [dispatch, resultKey]);

  const toggleAllFolds = useCallback(() => {
    if (!resultKey) return;
    dispatch({
      type: 'difference_folds_replaced',
      resultKey,
      collapsedFolders: anyCollapsed ? EMPTY_PATH_SET : new Set(folderPathsInLayout),
    });
  }, [anyCollapsed, dispatch, folderPathsInLayout, resultKey]);

  const toggleGrouping = useCallback(() => {
    const next = !grouped;
    if (resultKey) dispatch({ type: 'difference_grouping_changed', resultKey, grouped: next });
    const nextPreferences = { ...preferences, grouped: next };
    setPreferences(nextPreferences);
    persistPreferences(nextPreferences);
  }, [dispatch, grouped, persistPreferences, preferences, setPreferences, resultKey]);

  const clearSort = useCallback(() => {
    if (!resultKey) return;
    dispatch({ type: 'difference_sort_changed', resultKey, sort: null });
  }, [dispatch, resultKey]);

  const togglePathMode = useCallback(() => {
    const next: CompareWorkspacePreferences['pathMode'] = pathMode === 'relative' ? 'full' : 'relative';
    if (resultKey) dispatch({ type: 'path_mode_changed', resultKey, pathMode: next });
    const nextPreferences = { ...preferences, pathMode: next };
    setPreferences(nextPreferences);
    persistPreferences(nextPreferences);
  }, [dispatch, pathMode, persistPreferences, preferences, setPreferences, resultKey]);

  const changeResultView = useCallback((view: CompareResultView) => {
    if (resultKey) dispatch({ type: 'result_view_changed', resultKey, view });
    if (view === 'identical') setAdvancedFiltersAnchor(null);
  }, [dispatch, setAdvancedFiltersAnchor, resultKey]);

  return {
    changeFolderScope,
    changeResultView,
    changeSelectedResultTypes,
    clearAdvancedFilters,
    clearRunScope,
    clearSort,
    toggleAllFolds,
    toggleExpandedFolder,
    toggleGrouping,
    togglePanel,
    togglePathMode,
  };
}
