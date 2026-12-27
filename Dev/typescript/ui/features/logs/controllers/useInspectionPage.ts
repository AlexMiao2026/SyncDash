import { useCallback, useEffect, useRef, useState } from 'react';

import { RequestFence } from '#core/application/coordination/requestFence.ts';
import type { InspectionTarget } from '#core/types/generated/InspectionTarget.ts';

export function useInspectionRequest<T>() {
  const fence = useRef(new RequestFence());
  const [data, setData] = useState<T | null>(null);
  const [error, setError] = useState('');
  const [pending, setPending] = useState(false);
  useEffect(() => () => fence.current.invalidate(), []);
  const request = useCallback(async (load: () => Promise<T>) => {
    const ticket = fence.current.start('inspection');
    setPending(true);
    setError('');
    setData(null);
    try {
      const result = await load();
      if (fence.current.owns(ticket)) setData(result);
    } catch (failure) {
      if (fence.current.owns(ticket)) setError(String(failure));
    } finally {
      if (fence.current.owns(ticket)) setPending(false);
    }
  }, []);
  const clear = useCallback(() => {
    fence.current.invalidate();
    setPending(false);
    setError('');
    setData(null);
  }, []);
  return { data, pending, error, request, clear };
}

export function useInspectionPage<T extends { total: number }>(
  load: (offset: number, target: InspectionTarget | null) => Promise<T>,
) {
  const { data, pending, error, request } = useInspectionRequest<T>();
  const [starts, setStarts] = useState([0]);
  const offset = starts[starts.length - 1];
  const read = useCallback((target: InspectionTarget | null = null) => {
    void request(() => load(offset, target));
  }, [load, offset, request]);

  // Navigation and remounts may reload local data. A live probe is a
  // one-shot action and must never be replayed by React or by pagination.
  useEffect(() => read(), [read]);

  function navigation(count: number) {
    return {
      offset, count, total: data?.total ?? 0, pending,
      refresh: () => read(),
      previous: () => setStarts(starts.slice(0, -1)),
      next: () => setStarts([...starts, offset + count]),
    };
  }
  return { data, pending, error, read, navigation };
}
