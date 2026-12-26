import { useCallback, useLayoutEffect, useMemo, useRef, useState } from 'react';
import type { RunScopeFolderNode, RunScopeFolderRow } from '#core/domain/compare/runScope.ts';
import { useCssVariables } from '#ui/shared/hooks/useCssVariables.ts';
import { projectLogicalScrollTop, projectVirtualGeometry, rowIndexAtOffset } from '../model/virtualGeometry.ts';

const GAP = 2;
const OVERSCAN = 5;

// The filters and tree share one scroll container. Only the tree participates in the bounded
// projection, so the controls above it scroll naturally regardless of the number of folders.
export function useVirtualScopeFolders(rows: RunScopeFolderRow[], tabStopIndex: number) {
  const bodyRef = useRef<HTMLDivElement>(null);
  const listRef = useRef<HTMLDivElement>(null);
  const savedTop = useRef(0);
  const [measured] = useState(() => new WeakMap<RunScopeFolderNode, number>());
  const [viewport, setViewport] = useState({ top: 0, height: 0, width: 0 });
  const virtual = rows.length > 32;
  const heights = useMemo(() => {
    if (!virtual) return null;
    // The transfer/deletion line is optional. Width and nesting can wrap the share label, so
    // replace estimates with actual CSS heights as each folder enters the window.
    // Expanding a branch must preserve measurements above it, including offscreen ancestors.
    return Float64Array.from(rows, ({ node }) =>
      measured.get(node) ?? (node.transferBytes || node.deletionBytes ? 75 : 58));
  }, [rows, virtual, measured]);
  const [revision, setRevision] = useState(0);
  const offsets = useMemo(() => {
    if (!heights) return null;
    const positions = new Float64Array(heights.length + 1);
    for (let i = 0; i < heights.length; i++) positions[i + 1] = positions[i] + heights[i] + GAP;
    return positions;
  }, [heights, revision]);
  const logicalBodyHeight = offsets ? offsets[rows.length] - GAP : 0;
  const geometry = projectVirtualGeometry({
    logicalBodyHeight, headHeight: 0, viewportHeight: viewport.height, physicalScrollTop: viewport.top,
  });
  useCssVariables(listRef, {
    '--folder-list-height': virtual ? geometry.canvasHeight + 'px' : null,
  }, [geometry.canvasHeight, virtual, rows.length > 0]);

  const measure = useCallback(() => {
    const body = bodyRef.current;
    const list = listRef.current;
    if (!body || !list) return;
    savedTop.current = body.scrollTop;
    if (!virtual) return;
    const top = Math.max(0, body.getBoundingClientRect().top - list.getBoundingClientRect().top);
    const height = body.clientHeight;
    const width = body.clientWidth;
    setViewport(current => current.top === top && current.height === height && current.width === width
      ? current : { top, height, width });
  }, [virtual]);
  useLayoutEffect(() => {
    const body = bodyRef.current;
    if (!body || !listRef.current) return;
    body.scrollTop = savedTop.current;
    measure();
    body.addEventListener('scroll', measure, { passive: true });
    let previousHeight = body.clientHeight;
    const resize = new ResizeObserver(() => {
      const focused = document.activeElement;
      if (focused && listRef.current?.contains(focused)) {
        // Layout above the tree can shrink the panel after focus moves. Keep a visible
        // destination in view without snapping back to a row the user scrolled away from.
        const bounds = focused.getBoundingClientRect();
        const top = body.getBoundingClientRect().top;
        if (bounds.bottom > top && bounds.top < top + previousHeight) {
          focused.scrollIntoView({ block: 'nearest', inline: 'nearest' });
        }
      }
      previousHeight = body.clientHeight;
      measure();
    });
    resize.observe(body);
    return () => {
      body.removeEventListener('scroll', measure);
      resize.disconnect();
    };
  }, [measure, rows.length > 0]);

  const first = offsets ? rowIndexAtOffset(offsets, rows.length, geometry.logicalBodyTop) : 0;
  const from = Math.max(0, first - OVERSCAN);
  const to = offsets ? Math.min(rows.length, OVERSCAN + 1 + rowIndexAtOffset(
    offsets, rows.length, geometry.logicalBodyTop + viewport.height,
  )) : rows.length;
  const indices = Array.from({ length: to - from }, (_, i) => i + from);
  // Preserve the real focused element across wheel scrolls and a single roving tab stop.
  if (tabStopIndex >= 0 && tabStopIndex < from) indices.unshift(tabStopIndex);
  if (tabStopIndex >= to && tabStopIndex < rows.length) indices.push(tabStopIndex);

  useLayoutEffect(() => {
    const list = listRef.current;
    if (!list || !heights) return;
    let changed = false;
    for (const element of list.children) {
      const index = Number(element.getAttribute('data-folder-index'));
      const height = element.getBoundingClientRect().height;
      if (height > 0 && heights[index] !== height) {
        heights[index] = height;
        measured.set(rows[index].node, height);
        changed = true;
      }
    }
    if (changed) setRevision(current => current + 1);
  }, [rows, heights, measured, from, to, tabStopIndex, viewport.width, viewport.height]);

  const reveal = (index: number) => {
    const body = bodyRef.current;
    const list = listRef.current;
    if (!body || !list || !offsets) return;
    const listTop = list.getBoundingClientRect().top - body.getBoundingClientRect().top;
    const current = geometry.logicalBodyTop;
    const top = offsets[index];
    const bottom = offsets[index + 1] - GAP;
    if (top >= current && bottom <= current + body.clientHeight - Math.max(0, listTop)) return;
    body.scrollTop += listTop + projectLogicalScrollTop({
      logicalBodyHeight, headHeight: 0, viewportHeight: body.clientHeight,
      logicalScrollTop: top < current ? top : bottom - body.clientHeight,
    });
    // A native scroll event arrives after focus is committed. Mount and measure the entire
    // destination window now so newly measured neighbors cannot push focus out of view.
    measure();
  };

  return {
    bodyRef, listRef, indices, reveal, virtual, revision,
    rowTop: (index: number) => offsets
      ? offsets[index] + geometry.physicalScrollTop - geometry.logicalBodyTop
      : null,
  };
}
