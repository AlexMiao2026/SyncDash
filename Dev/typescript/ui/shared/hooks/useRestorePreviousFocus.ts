import { useCallback, useRef } from 'react';

/**
 * Capture the opener on mount. Restore one frame after teardown if still attached,
 * since focusing a detached node moves focus to body. The callback is stable.
 */
export function useRestorePreviousFocus(): () => void {
  const previousFocus = useRef(
    document.activeElement instanceof HTMLElement ? document.activeElement : null,
  );
  return useCallback(() => {
    const previous = previousFocus.current;
    if (previous?.isConnected) requestAnimationFrame(() => previous.focus());
  }, []);
}
