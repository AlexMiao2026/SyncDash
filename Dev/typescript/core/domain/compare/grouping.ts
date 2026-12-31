// Display order is independent of Run Scope. Apply keeps engine order so children precede directory deletion.

import { relativePathBaseName } from '#core/shared/format.ts';
import { owningFolderOf, ROOT_FOLDER_PATH } from './folders.ts';
import { effectiveOperation, keySpec, isExecutableOperation, resolutionSteps, sortValue, type Resolutions } from './plan.ts';
import type { PlanDto, Sort } from './plan.ts';

/// Use bare indices to avoid a presentation object per file in large plans.
export type RowSpec =
  | number
  | {
    kind: 'folder';
    /// Stable full relative path. Empty string is the first-class root-level result bucket.
    folderPath: string;
    depth: number;
    /// One contiguous subtree range supports recursive selection without duplicating indices per ancestor.
    start: number;
    end: number;
    count: number;
    executableCount: number;
    bytes: number;
  };

/// Direct rows precede descendants. Aggregates cover the in-scope subtree.
/// Root-level files form a sibling of top-level folders. The synthetic root stays hidden.
export interface FolderNode {
  path: string;
  depth: number;
  directCount: number;
  children: FolderNode[];
  firstPlanIndex: number;
  start: number;
  end: number;
  count: number;
  executableCount: number;
  bytes: number;
}

interface WorkFolder extends FolderNode {
  id: number;
  children: WorkFolder[];
}

export interface PlanLayout {
  /// In-scope rows in display order — what CSV exports and flattenLayout walks.
  displayOrder: number[];
  /// null when the view is flat; otherwise the roots of the real directory tree.
  folderTree: FolderNode[] | null;
}

export interface LayoutInput {
  resolutions?: Resolutions;
  plan: PlanDto;
  reversedRows: boolean[];
  /// From computeInScopeIndices(): membership, in plan order.
  inScopeIndices: number[];
  grouped: boolean;
  sort: Sort | null;
}

/// Missing sides sort last in both directions. The caller breaks ties in plan order.
type Rank = (left: number, right: number) => number;

function numericRank(
  missing: ArrayLike<number>,
  numericValues: ArrayLike<number>,
  direction: 1 | -1,
): Rank {
  return (left, right) => (
    (missing[left] - missing[right])
    || (numericValues[left] - numericValues[right]) * direction
  );
}

function textRank(
  missing: ArrayLike<number>,
  textValues: ArrayLike<string>,
  direction: 1 | -1,
): Rank {
  return (left, right) => (
    (missing[left] - missing[right])
    || (textValues[left] < textValues[right]
      ? -direction
      : textValues[left] > textValues[right]
        ? direction
        : 0)
  );
}

/// Sort direct rows within folders and siblings by subtree aggregates.
/// Without an explicit sort, preserve first appearance in plan order.
export function buildLayout(input: LayoutInput): PlanLayout {
  const { plan, reversedRows, inScopeIndices, grouped, sort } = input;
  const operationCount = plan.ops.length;

  const isText = !!sort && keySpec(sort.key).kind === 'text';
  const rowMissing = new Int8Array(sort ? operationCount : 0);
  const rowNumber = new Float64Array(sort && !isText ? operationCount : 0);
  const rowText: string[] = new Array(sort && isText ? operationCount : 0);
  if (sort) {
    for (const index of inScopeIndices) {
      const [missing, numericValue, textValue] = sortValue(plan, reversedRows, index, sort.key);
      rowMissing[index] = missing;
      if (isText) rowText[index] = textValue; else rowNumber[index] = numericValue;
    }
  }
  const rankRow: Rank | null = !sort ? null
    : isText
      ? textRank(rowMissing, rowText, sort.dir)
      : numericRank(rowMissing, rowNumber, sort.dir);
  const compareRows = rankRow && ((left: number, right: number) => (
    rankRow(left, right) || left - right
  ));

  if (!grouped) {
    if (!compareRows) return { displayOrder: inScopeIndices, folderTree: null };
    return { displayOrder: [...inScopeIndices].sort(compareRows), folderTree: null };
  }

  const roots: WorkFolder[] = [];
  const folderByPath = new Map<string, WorkFolder>();
  const directByFolder: number[][] = [];

  const makeFolder = (
    path: string,
    depth: number,
    firstPlanIndex: number,
    parent: WorkFolder | null,
  ): WorkFolder => {
    const node: WorkFolder = {
      id: directByFolder.length, path, depth, directCount: 0, children: [], firstPlanIndex,
      start: 0, end: 0, count: 0, executableCount: 0, bytes: 0,
    };
    directByFolder.push([]);
    folderByPath.set(path, node);
    if (parent) parent.children.push(node); else roots.push(node);
    return node;
  };

  /// The empty path owns root files only. Real top-level folders are its siblings.
  const ensureFolder = (folderPath: string, firstPlanIndex: number): WorkFolder => {
    // Reuse known directories to avoid rebuilding prefixes for each file.
    const exact = folderByPath.get(folderPath);
    if (exact) {
      if (firstPlanIndex < exact.firstPlanIndex) exact.firstPlanIndex = firstPlanIndex;
      return exact;
    }
    if (folderPath === ROOT_FOLDER_PATH) {
      return makeFolder(ROOT_FOLDER_PATH, 0, firstPlanIndex, null);
    }
    let parent: WorkFolder | null = null;
    let full = '';
    const parts = folderPath.split('/');
    for (let depth = 0; depth < parts.length; depth++) {
      full = full ? `${full}/${parts[depth]}` : parts[depth];
      let node = folderByPath.get(full);
      if (!node) node = makeFolder(full, depth, firstPlanIndex, parent);
      if (firstPlanIndex < node.firstPlanIndex) node.firstPlanIndex = firstPlanIndex;
      parent = node;
    }
    return parent!;
  };

  for (const index of inScopeIndices) {
    const owner = ensureFolder(owningFolderOf(effectiveOperation(plan, reversedRows, index)), index);
    directByFolder[owner.id].push(index);
  }

  // Per-folder aggregates avoid duplicating descendant indices at every depth.
  const folderMissing = new Int8Array(sort ? directByFolder.length : 0);
  const folderNumber = new Float64Array(sort && !isText ? directByFolder.length : 0);
  const folderText: string[] = new Array(sort && isText ? directByFolder.length : 0);
  const fold = sort ? keySpec(sort.key).fold : null;
  const rankFolder: Rank | null = !sort ? null
    : (isText || fold === 'dir')
      ? textRank(folderMissing, folderText, sort.dir)
      : numericRank(folderMissing, folderNumber, sort.dir);

  // VFS paths can exceed JavaScript's recursion limit.
  const postorder: WorkFolder[] = [];
  const pending: WorkFolder[] = [...roots];
  while (pending.length > 0) {
    const node = pending.pop()!;
    postorder.push(node);
    for (const child of node.children) pending.push(child);
  }

  for (let position = postorder.length - 1; position >= 0; position--) {
    const node = postorder[position];
    const direct = directByFolder[node.id];
    if (compareRows) direct.sort(compareRows);
    node.directCount = direct.length;

    // Spreading all indices into Math.min could overflow the JavaScript call stack.
    let firstPlanIndex = node.firstPlanIndex;
    let count = node.directCount;
    let executableCount = 0;
    let bytes = 0;
    for (const index of direct) {
      const operation = effectiveOperation(plan, reversedRows, index);
      const steps = resolutionSteps(plan, index, input.resolutions?.[index]);
      if (isExecutableOperation(operation) || steps) executableCount++;
      bytes += steps ? steps.reduce((n, op) => n + (op.action === 'copy' || op.action === 'update' ? op.size ?? 0 : 0), 0)
        : operation.size ?? 0;
    }
    for (const child of node.children) {
      firstPlanIndex = Math.min(firstPlanIndex, child.firstPlanIndex);
      count += child.count;
      executableCount += child.executableCount;
      bytes += child.bytes;
    }
    node.firstPlanIndex = firstPlanIndex;
    node.count = count;
    node.executableCount = executableCount;
    node.bytes = bytes;

    if (sort && fold) {
      if (fold === 'dir') {
        // Siblings share the same parent prefix, so their segment is the meaningful tree key.
        folderText[node.id] = node.path === ROOT_FOLDER_PATH
          ? ROOT_FOLDER_PATH
          : relativePathBaseName(node.path).toLowerCase();
      } else {
        let missing = 1;
        let num = fold === 'sum' ? 0 : fold === 'min' ? Infinity : -Infinity;
        let text = '';
        const take = (miss: number, value: number, label: string): void => {
          if (miss) return;
          missing = 0;
          if (isText) {
            if (text === '' || (fold === 'min' ? label < text : label > text)) text = label;
          } else if (fold === 'sum') num += value;
          else if (fold === 'min') num = Math.min(num, value);
          else num = Math.max(num, value);
        };
        for (const index of direct) {
          take(rowMissing[index], rowNumber[index], rowText[index]);
        }
        for (const child of node.children) {
          take(folderMissing[child.id], folderNumber[child.id], folderText[child.id]);
        }
        folderMissing[node.id] = missing;
        if (isText) folderText[node.id] = text; else folderNumber[node.id] = missing ? 0 : num;
      }
    }

    node.children.sort((left, right) => (
      (rankFolder?.(left.id, right.id) ?? 0)
      || left.firstPlanIndex - right.firstPlanIndex
    ));
  }

  roots.sort((left, right) => (
    (rankFolder?.(left.id, right.id) ?? 0)
    || left.firstPlanIndex - right.firstPlanIndex
  ));

  // One DFS order keeps subtrees contiguous for CSV, selection and rendering.
  const displayOrder: number[] = new Array(inScopeIndices.length);
  let cursor = 0;
  const preorder: WorkFolder[] = [];
  for (let rootIndex = roots.length - 1; rootIndex >= 0; rootIndex--) {
    preorder.push(roots[rootIndex]);
  }
  while (preorder.length > 0) {
    const node = preorder.pop()!;
    node.start = cursor;
    // Do not spread: a single flat directory can hold more rows than V8 accepts as call arguments.
    for (const index of directByFolder[node.id]) displayOrder[cursor++] = index;
    node.end = node.start + node.count;
    for (let childIndex = node.children.length - 1; childIndex >= 0; childIndex--) {
      preorder.push(node.children[childIndex]);
    }
  }

  return { displayOrder, folderTree: roots };
}

/// Collapse hides a whole subtree without affecting check state or display order.
export function flattenLayout(layout: PlanLayout, collapsed: ReadonlySet<string>): RowSpec[] {
  if (!layout.folderTree) return layout.displayOrder;
  const rows: RowSpec[] = [];
  const pending: FolderNode[] = [];
  for (let rootIndex = layout.folderTree.length - 1; rootIndex >= 0; rootIndex--) {
    pending.push(layout.folderTree[rootIndex]);
  }
  while (pending.length > 0) {
    const node = pending.pop()!;
    rows.push({
      kind: 'folder', folderPath: node.path, depth: node.depth,
      start: node.start, end: node.end, count: node.count,
      executableCount: node.executableCount, bytes: node.bytes,
    });
    if (collapsed.has(node.path)) continue;
    for (let position = node.start; position < node.start + node.directCount; position++) {
      rows.push(layout.displayOrder[position]);
    }
    for (let childIndex = node.children.length - 1; childIndex >= 0; childIndex--) {
      pending.push(node.children[childIndex]);
    }
  }
  return rows;
}

export function layoutFolderPaths(layout: PlanLayout): string[] {
  if (!layout.folderTree) return [];
  const folderPaths: string[] = [];
  const pending: FolderNode[] = [];
  for (let rootIndex = layout.folderTree.length - 1; rootIndex >= 0; rootIndex--) {
    pending.push(layout.folderTree[rootIndex]);
  }
  while (pending.length > 0) {
    const node = pending.pop()!;
    folderPaths.push(node.path);
    for (let childIndex = node.children.length - 1; childIndex >= 0; childIndex--) {
      pending.push(node.children[childIndex]);
    }
  }
  return folderPaths;
}
