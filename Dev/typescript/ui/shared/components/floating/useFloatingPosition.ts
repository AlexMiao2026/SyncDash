import { useLayoutEffect, useRef, type RefObject } from 'react';
import { clampFloatingPanel } from './geometry.ts';

/// Callers supply fallback dimensions until the panel has a measurable layout.
export interface FloatingPlacement {
  left: number;
  top: number;
  width: number;
  height: number;
}

interface FloatingPositionOptions {
  /// Skipped entirely while false, so a closed panel installs no listeners.
  enabled?: boolean;
  /// Follow scrolling anchors only. Fixed or dismiss-on-scroll panels stay put.
  repositionOnScroll?: boolean;
  /// Re-clamp when the panel's own content changes its height.
  observeSelf?: boolean;
  /// What `measure` reads besides the panel element itself.
  deps: readonly unknown[];
}

/** Tauri CSP requires CSSOM positioning. Start offscreen until the first clamped measurement. */
export function useFloatingPosition<E extends HTMLElement>(
  panelRef: RefObject<E | null>,
  measure: (panel: E) => FloatingPlacement | null,
  options: FloatingPositionOptions,
): void {
  const { enabled = true, repositionOnScroll = false, observeSelf = false, deps } = options;
  const latestMeasure = useRef(measure);
  latestMeasure.current = measure;

  useLayoutEffect(() => {
    const panel = panelRef.current;
    if (!enabled || !panel) return;
    const updatePosition = () => {
      const placement = latestMeasure.current(panel);
      if (!placement) return;
      const position = clampFloatingPanel(
        placement.left,
        placement.top,
        placement.width,
        placement.height,
      );
      panel.style.setProperty('--floating-panel-top', `${position.top}px`);
      panel.style.setProperty('--floating-panel-left', `${position.left}px`);
    };
    updatePosition();
    window.addEventListener('resize', updatePosition);
    if (repositionOnScroll) document.addEventListener('scroll', updatePosition, true);
    const resizeObserver = observeSelf ? new ResizeObserver(updatePosition) : null;
    resizeObserver?.observe(panel);
    return () => {
      resizeObserver?.disconnect();
      window.removeEventListener('resize', updatePosition);
      if (repositionOnScroll) document.removeEventListener('scroll', updatePosition, true);
      panel.style.removeProperty('--floating-panel-top');
      panel.style.removeProperty('--floating-panel-left');
    };
  }, [panelRef, enabled, repositionOnScroll, observeSelf, ...deps]);
}
