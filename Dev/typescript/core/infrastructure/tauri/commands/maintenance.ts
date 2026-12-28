import { invoke } from '@tauri-apps/api/core';
import type { BaselinePreview } from '#core/types/generated/BaselinePreview.ts';
import type { InspectionTarget } from '#core/types/generated/InspectionTarget.ts';
import type { JobSaveDto } from '#core/types/generated/JobSaveDto.ts';
import type { PairPreview } from '#core/types/generated/PairPreview.ts';
import type { UndoPreview } from '#core/types/generated/UndoPreview.ts';
import type { UndoRun } from '#core/types/generated/UndoRun.ts';

export const undoRuns = (target: InspectionTarget, offset: number) =>
  invoke<UndoRun[]>('undo_runs', { target, offset });
export const previewUndo = (target: InspectionTarget, run: string, path: string | null, offset: number) =>
  invoke<UndoPreview>('preview_undo', { target, run, path, offset });
export const applyUndo = (target: InspectionTarget, run: string, path: string | null, approval: string) =>
  invoke<number>('apply_undo', { target, run, path, approval });
export const previewBaseline = (target: InspectionTarget) =>
  invoke<BaselinePreview>('preview_baseline', { target });
export const applyBaseline = (target: InspectionTarget, approval: string) =>
  invoke<void>('apply_baseline', { target, approval });
export const exportPair = (target: InspectionTarget) => invoke<string>('export_pair', { target });
export const previewPair = (code: string, name: string, host: string) =>
  invoke<PairPreview>('preview_pair', { code, name, host });
export const importPair = (code: string, name: string, host: string, approval: string) =>
  invoke<JobSaveDto>('import_pair', { code, name, host, approval });
