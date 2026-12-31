const ROVING_FOCUS_KEYS = ['ArrowDown', 'ArrowRight', 'ArrowUp', 'ArrowLeft', 'Home', 'End'] as const;

export type RovingFocusKey = typeof ROVING_FOCUS_KEYS[number];

export function isRovingFocusKey(key: string): key is RovingFocusKey {
  return (ROVING_FOCUS_KEYS as readonly string[]).includes(key);
}

/// Widgets choose which axes they consume. Wrap accepted keys and return null for no movement.
export function rovingFocusIndex(
  key: RovingFocusKey,
  current: number,
  itemCount: number,
): number | null {
  if (itemCount === 0) return null;
  if (key === 'Home') return 0;
  if (key === 'End') return itemCount - 1;
  if (key === 'ArrowDown' || key === 'ArrowRight') return current < 0 ? 0 : (current + 1) % itemCount;
  return current < 0 ? itemCount - 1 : (current - 1 + itemCount) % itemCount;
}
