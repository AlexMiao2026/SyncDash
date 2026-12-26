import { useCallback, useEffect, useRef, useState } from 'react';
import {
  calculateWindowRate,
  newRunState,
  progressClockRunning,
} from '#core/application/progress/runstate.ts';
import type { RunState } from '#core/application/progress/runstate.ts';
import { formatCount, humanByteRate } from '#core/shared/format.ts';

/** Owns the mutable run snapshot and the deliberately throttled render clock. */
export function useProgressRunSession() {
  const runStateRef = useRef<RunState>(newRunState());
  const clockRunning = progressClockRunning(runStateRef.current);
  const [, setRenderRevision] = useState(0);
  const requestRender = useCallback(() => setRenderRevision((revision) => revision + 1), []);

  useEffect(() => {
    // A minimized window still publishes native progress through this render clock.
    if (!clockRunning) return;
    const renderIntervalId = window.setInterval(requestRender, 500);
    return () => window.clearInterval(renderIntervalId);
  }, [clockRunning, requestRender]);

  const formatByteRate = useCallback((runState: RunState) => {
    const rate = calculateWindowRate(runState, 4000);
    return rate ? humanByteRate(rate.bytesPerSecond) : '';
  }, []);
  const formatItemRate = useCallback((runState: RunState) => {
    const rate = calculateWindowRate(runState, 4000);
    if (!rate) return '';
    const items = Math.round(rate.itemsPerSecond);
    return `${formatCount(items)} ${items === 1 ? 'item' : 'items'}/s`;
  }, []);

  return {
    currentRunState: runStateRef.current,
    formatByteRate,
    formatItemRate,
    requestRender,
    runStateRef,
  };
}
