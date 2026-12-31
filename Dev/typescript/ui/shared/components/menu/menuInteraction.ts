import { useEffect, useRef, type KeyboardEvent as ReactKeyboardEvent, type RefObject } from 'react';
import { rovingFocusIndex, type RovingFocusKey } from '../a11y.ts';

export function directMenuItems(panel: HTMLElement): HTMLElement[] {
  return [...panel.querySelectorAll<HTMLElement>(
    '[role="menuitem"], [role="menuitemcheckbox"], [role="menuitemradio"]',
  )].filter((item) => (
    item.closest('[role="menu"]') === panel
    && !item.matches(':disabled, [aria-disabled="true"]')
  ));
}

export function moveMenuFocus(
  event: ReactKeyboardEvent<HTMLElement>,
  panel: HTMLElement,
): boolean {
  // Reserve horizontal arrows for submenu traversal.
  if (!['ArrowDown', 'ArrowUp', 'Home', 'End'].includes(event.key)) return false;
  const menuItems = directMenuItems(panel);
  const currentIndex = menuItems.indexOf(document.activeElement as HTMLElement);
  const nextIndex = rovingFocusIndex(
    event.key as RovingFocusKey,
    currentIndex,
    menuItems.length,
  );
  if (nextIndex === null) return false;
  event.preventDefault();
  event.stopPropagation();
  menuItems[nextIndex]?.focus();
  return true;
}

export function useOutsidePointerDismissal(
  open: boolean,
  close: () => void,
  inside: RefObject<HTMLElement | null>[],
) {
  const latestClose = useRef(close);
  latestClose.current = close;

  useEffect(() => {
    if (!open) return;
    const handleMouseDown = (event: MouseEvent) => {
      if (inside.some((insideRef) => insideRef.current?.contains(event.target as Node))) return;
      latestClose.current();
    };
    document.addEventListener('mousedown', handleMouseDown);
    return () => document.removeEventListener('mousedown', handleMouseDown);
    // Only the wrapper array changes each render. Its refs are stable.
  }, [open]);
}
