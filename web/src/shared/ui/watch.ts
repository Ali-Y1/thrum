// Long polls: the org's change count (the board), and an item's conversation.

import { useEffect, useRef, useState } from 'react';
import { ApiError, isAbort } from '../../api/client';
import type { Session } from '../session';

/** Waits [ms], or until [signal] aborts. */
export function pause(ms: number, signal: AbortSignal): Promise<void> {
  return new Promise((resolve) => {
    const timer = setTimeout(resolve, ms);
    signal.addEventListener('abort', () => {
      clearTimeout(timer);
      resolve();
    });
  });
}

/** How long one read of the board waits for news, in seconds. */
export const changesWaitSeconds = 20;

/**
 * Listens to org [orgKey] and calls [onChange] whenever something on its cards
 * changes: a move, a station starting or finishing, a message. True once the
 * first count is read: the cards are read after it, so nothing between the two
 * is missed.
 */
export function useOrgChanges(session: Session, orgKey: string, onChange: () => void): boolean {
  const [ready, setReady] = useState(false);
  const changed = useRef(onChange);
  useEffect(() => {
    changed.current = onChange;
  });
  useEffect(() => {
    const abort = new AbortController();
    const signal = abort.signal;
    void (async () => {
      let seen: number | null = null;
      try {
        seen = await session.request((api) => api.orgChanges(orgKey, null, 0, signal));
      } catch (e) {
        if (signal.aborted || (e instanceof ApiError && e.isUnauthenticated)) return;
      }
      setReady(true);
      while (!signal.aborted) {
        try {
          const now: number = await session.request((api) =>
            api.orgChanges(orgKey, seen, seen == null ? 0 : changesWaitSeconds, signal),
          );
          if (signal.aborted) return;
          if (now !== seen) changed.current();
          seen = now;
        } catch (e) {
          if (signal.aborted || isAbort(e)) return;
          if (e instanceof ApiError && e.isUnauthenticated) return;
          await pause(3000, signal);
        }
      }
    })();
    return () => abort.abort();
  }, [session, orgKey]);
  return ready;
}
