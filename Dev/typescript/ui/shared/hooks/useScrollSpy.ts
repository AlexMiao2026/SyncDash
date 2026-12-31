import { useCallback, useEffect, useRef, useState } from 'react';

// The element is passed directly because a ref object's stable identity cannot signal replacement.

/// Match the sticky heading height in styles/overlays.css so activation tracks the heading.
const STICKY_H = 30;

/// Release the smooth-scroll pin on arrival or timeout. Short final sections may never reach the target.
const SMOOTH_SCROLL_HOLD_MS = 600;

interface ScrollSpy {
  /// The section in view, or the target while smooth scrolling is in progress.
  active: string;
  /// Stable callbacks prevent React from rebuilding the section map on each render.
  register: (sectionId: string) => (element: HTMLElement | null) => void;
  scrollTo: (sectionId: string, smooth?: boolean) => void;
}

/// `sectionIds` must be referentially stable; a fresh array re-subscribes the scroll listener.
export function useScrollSpy(scrollPane: HTMLElement | null, sectionIds: string[]): ScrollSpy {
  const [activeSectionId, setActiveSectionId] = useState(sectionIds[0] ?? '');
  const sectionElementsRef = useRef(new Map<string, HTMLElement>());
  const registrationCallbacksRef = useRef(
    new Map<string, (element: HTMLElement | null) => void>(),
  );
  const activeSectionHoldRef = useRef<{ sectionId: string; expiresAt: number } | null>(null);

  const register = useCallback((sectionId: string) => {
    let registrationCallback = registrationCallbacksRef.current.get(sectionId);
    if (!registrationCallback) {
      registrationCallback = (element: HTMLElement | null) => {
        if (element) sectionElementsRef.current.set(sectionId, element);
        else sectionElementsRef.current.delete(sectionId);
      };
      registrationCallbacksRef.current.set(sectionId, registrationCallback);
    }
    return registrationCallback;
  }, []);

  const measureActiveSection = useCallback(() => {
    if (!scrollPane || sectionIds.length === 0) return;

    const activeSectionHold = activeSectionHoldRef.current;
    if (activeSectionHold) {
      const targetSection = sectionElementsRef.current.get(activeSectionHold.sectionId);
      const targetScrollTop = targetSection
        ? Math.max(0, targetSection.offsetTop - STICKY_H)
        : null;
      const targetReached = targetScrollTop !== null
        && Math.abs(scrollPane.scrollTop - targetScrollTop) < 2;
      if (targetReached || performance.now() > activeSectionHold.expiresAt) {
        activeSectionHoldRef.current = null;
      } else {
        setActiveSectionId(activeSectionHold.sectionId);
        return;
      }
    }

    // A short final section may never reach the activation line.
    if (scrollPane.scrollTop + scrollPane.clientHeight >= scrollPane.scrollHeight - 2) {
      setActiveSectionId(sectionIds[sectionIds.length - 1]);
      return;
    }

    // offsetTop is pane-relative because styles/overlays.css positions .ed-pane.
    const activationLine = scrollPane.scrollTop + STICKY_H + 8;
    let measuredActiveSectionId = sectionIds[0];
    for (const sectionId of sectionIds) {
      const sectionElement = sectionElementsRef.current.get(sectionId);
      if (sectionElement && sectionElement.offsetTop <= activationLine) {
        measuredActiveSectionId = sectionId;
      }
    }
    setActiveSectionId(measuredActiveSectionId);
  }, [scrollPane, sectionIds]);

  useEffect(() => {
    if (!scrollPane) return;
    let pendingAnimationFrameId: number | null = null;
    const handleScroll = () => {
      if (pendingAnimationFrameId !== null) return;
      pendingAnimationFrameId = requestAnimationFrame(() => {
        pendingAnimationFrameId = null;
        measureActiveSection();
      });
    };
    scrollPane.addEventListener('scroll', handleScroll, { passive: true });
    measureActiveSection();
    return () => {
      scrollPane.removeEventListener('scroll', handleScroll);
      if (pendingAnimationFrameId !== null) cancelAnimationFrame(pendingAnimationFrameId);
    };
  }, [measureActiveSection, scrollPane]);

  // Pinning `active` stops the rail strobing through intermediate sections during smooth scrolling.
  const scrollTo = useCallback((sectionId: string, smooth = true) => {
    const sectionElement = sectionElementsRef.current.get(sectionId);
    if (!scrollPane || !sectionElement) return;
    activeSectionHoldRef.current = {
      sectionId,
      expiresAt: performance.now() + SMOOTH_SCROLL_HOLD_MS,
    };
    setActiveSectionId(sectionId);
    scrollPane.scrollTo({
      top: Math.max(0, sectionElement.offsetTop - STICKY_H),
      behavior: smooth ? 'smooth' : 'auto',
    });
  }, [scrollPane]);

  return { active: activeSectionId, register, scrollTo };
}
