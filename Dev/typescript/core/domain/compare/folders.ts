import { parentRelativePath } from '#core/shared/format.ts';
import type { PlanOperation } from './plan.ts';

export const ROOT_FOLDER_PATH = '';
export const ROOT_LEVEL_LABEL = 'Root Level';

/// Scope and display group directory deletions under the target directory and other operations under their parent.
export function owningFolderOf(operation: PlanOperation): string {
  return operation.action === 'delete_dir' ? operation.path : parentRelativePath(operation.path);
}
