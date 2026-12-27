import type { Resolutions } from '#core/domain/compare/plan.ts';
import { useMemo } from 'react';
import { executableRow } from '#core/domain/compare/plan.ts';
import type { PlanDto } from '#core/domain/compare/plan.ts';

interface UsePlanTableSelectionProps {
  plan: PlanDto;
  resolutions: Resolutions;
  reversedRows: boolean[];
  includedRows: boolean[];
  displayOrder: number[];
  inScopeIndices: number[];
  grouped: boolean;
}

export function usePlanTableSelection(props: UsePlanTableSelectionProps) {
  const { plan, resolutions, reversedRows, includedRows, displayOrder, inScopeIndices, grouped } = props;

  return useMemo(() => {
    // The same pass supplies the header and the prefix counts for collapsed subtrees.
    const prefixCounts = new Uint32Array(grouped ? displayOrder.length + 1 : 0);
    const executable = (index: number) => executableRow(plan, reversedRows, index, resolutions);
    let selectable = 0;
    let selected = 0;
    for (let position = 0; position < displayOrder.length; position++) {
      const index = displayOrder[position];
      if (executable(index)) {
        selectable++;
        if (includedRows[index]) selected++;
      }
      if (grouped) prefixCounts[position + 1] = selected;
    }
    return {
      hasExecutableRows: selectable > 0,
      executableInScope: () => selectable === inScopeIndices.length
        ? inScopeIndices : inScopeIndices.filter(executable),
      allExecutableRowsSelectedForSync: selectable > 0 && selected === selectable,
      someExecutableRowsSelectedForSync: selected > 0,
      synchronizationSelectionCountPrefix: prefixCounts,
    };
  }, [plan, resolutions, reversedRows, includedRows, displayOrder, inScopeIndices, grouped]);
}
