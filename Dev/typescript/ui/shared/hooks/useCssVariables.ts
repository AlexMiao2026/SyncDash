import { useLayoutEffect, useRef, type RefObject } from 'react';

/**
 * CSP requires CSSOM updates. Null removes the property.
 * Explicit dependencies avoid rewriting virtual rows for fresh object literals.
 */
export function useCssVariables<E extends HTMLElement>(
  target: RefObject<E | null>,
  variables: Record<string, string | null>,
  deps: readonly unknown[],
): void {
  const latestVariables = useRef(variables);
  latestVariables.current = variables;

  useLayoutEffect(() => {
    const element = target.current;
    if (!element) return;
    const names = Object.keys(latestVariables.current);
    for (const name of names) {
      const value = latestVariables.current[name];
      if (value === null) element.style.removeProperty(name);
      else element.style.setProperty(name, value);
    }
    return () => {
      for (const name of names) element.style.removeProperty(name);
    };
  }, [target, ...deps]);
}
