import type { PathInfo } from '#core/types/generated/PathInfo.ts';

/// Deferred network probes stay neutral until connectivity is known.
export function endpointInputState(info: PathInfo | undefined, value: string): '' | 'good' | 'bad' {
  if (!info || !value.trim()) return '';
  switch (info.readiness) {
    case 'ready': return 'good';
    case 'missing':
    case 'not_directory':
    case 'invalid': return 'bad';
    case 'empty':
    case 'deferred':
    case 'unobservable': return '';
  }
}
