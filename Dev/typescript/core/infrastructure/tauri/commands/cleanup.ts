import { invoke } from '@tauri-apps/api/core';
import type { InspectionTarget } from '#core/types/generated/InspectionTarget.ts';
import type { CleanupPolicy } from '#core/types/generated/CleanupPolicy.ts';
import type { CleanupPreview } from '#core/types/generated/CleanupPreview.ts';

export const cleanupPolicy = (target: InspectionTarget) =>
  invoke<CleanupPolicy | null>('cleanup_policy', { target });
export const previewCleanup = (target: InspectionTarget, policy: CleanupPolicy) =>
  invoke<CleanupPreview>('preview_cleanup', { target, policy });
export const applyCleanup = (target: InspectionTarget, policy: CleanupPolicy, approval: string) =>
  invoke<CleanupPreview>('apply_cleanup', { target, policy, approval });
export const disableCleanup = (target: InspectionTarget) => invoke<void>('disable_cleanup', { target });
