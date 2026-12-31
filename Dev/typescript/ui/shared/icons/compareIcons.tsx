import { ArrowLeft, ArrowRight, Copy, CornerUpRight, Info, Pencil, Trash2, Zap } from 'lucide-react';
import type { ReactNode } from 'react';
import type { ResultType, ActionDirection } from '#core/domain/compare/plan.ts';

// Rendering stays in the React layer while the exhaustive result-type vocabulary remains in core.
export const RESULT_TYPE_ICON: Record<ResultType, ReactNode> = {
  copy: <Copy size={12} />,
  update: <Pencil size={12} />,
  // Use a corner arrow to distinguish moves from the adjacent direction arrow.
  move: <CornerUpRight size={12} />,
  delete: <Trash2 size={12} />,
  conflict: <Zap size={12} />,
  note: <Info size={12} />,
};

export const DIRECTION_ICON: Record<ActionDirection, ReactNode> = {
  right: <ArrowRight size={12} />,
  left: <ArrowLeft size={12} />,
};
