import type { ComponentProps } from 'react';
import { CircleCheck, FolderSearch } from 'lucide-react';
import type { CompareResultView } from '#core/application/compare-workspace/compareWorkspaceModel.ts';
import type { PlanDto } from '#core/domain/compare/plan.ts';
import { ComparePanel } from '#ui/features/compare-run/components/ComparePanel.tsx';
import { IdenticalResultsPanel } from '#ui/features/compare-results/components/IdenticalResultsPanel.tsx';
import { PlanTable } from '#ui/features/compare-results/components/PlanTable.tsx';
import { RunScopePanel } from '#ui/features/compare-results/components/RunScopePanel.tsx';
import { Placeholder } from '#ui/shared/components/feedback/Placeholder.tsx';

interface WorkspaceResultsSectionProps {
  plan: PlanDto | null;
  hasSelectedJob: boolean;
  resultView: CompareResultView;
  hasDifferences: boolean;
  compareActive: boolean;
  resultPanelId: string;
  differencesTabId: string;
  identicalTabId: string;
  setResultViewportElement: (element: HTMLDivElement | null) => void;
  runScopeProps: ComponentProps<typeof RunScopePanel> | null;
  comparePanelProps: ComponentProps<typeof ComparePanel>;
  identicalResultsProps: ComponentProps<typeof IdenticalResultsPanel> | null;
  planTableProps: ComponentProps<typeof PlanTable> | null;
}

export function WorkspaceResultsSection({
  plan,
  hasSelectedJob,
  resultView,
  hasDifferences,
  compareActive,
  resultPanelId,
  differencesTabId,
  identicalTabId,
  setResultViewportElement,
  runScopeProps,
  comparePanelProps,
  identicalResultsProps,
  planTableProps,
}: WorkspaceResultsSectionProps) {
  return (
    <>
      <div className="results-layout">
        {runScopeProps && <RunScopePanel {...runScopeProps} />}
        {/* A callback ref into state, not a useRef: the table measures this element, and a child's
            effects run before an ancestor host ref attaches — so on mount a ref would still be
            null exactly when the virtual window first needs it */}
        <div
          id={resultPanelId}
          className="results-viewport"
          role={plan && !compareActive ? 'tabpanel' : undefined}
          aria-labelledby={plan && !compareActive
            ? (resultView === 'identical' ? identicalTabId : differencesTabId)
            : undefined}
          ref={setResultViewportElement}
        >
          {compareActive ? (
            <ComparePanel {...comparePanelProps} />
          ) : resultView === 'identical' && identicalResultsProps ? (
            <IdenticalResultsPanel {...identicalResultsProps} />
          ) : hasDifferences && planTableProps ? (
            <PlanTable {...planTableProps} />
          ) : plan ? (
            <Placeholder
              icon={<CircleCheck size={26} className="icon-ok" />}
              title="No differences in this scope"
              description="No changes are planned. Open Identical to see matching files. Check exclusions and scan warnings before assuming all files match."
            />
          ) : (
            <Placeholder
              icon={<FolderSearch size={26} />}
              title={hasSelectedJob ? 'Ready to compare' : 'Select a job'}
              description={hasSelectedJob
                ? 'Compare both folders with F5 or Ctrl+R to review changes before applying them.'
                : 'Choose a saved job or create one in Jobs to compare two folders.'}
            />
          )}
        </div>
      </div>
    </>
  );
}
