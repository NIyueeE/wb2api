import { useCallback, useEffect, useRef, useState } from "react";

import { api } from "../api/client";
import type { LogLine } from "../api/types";
import { errorMessage } from "../lib/errors";

export interface LogTail {
  lines: LogLine[];
  loading: boolean;
  error: string | null;
  overflow: boolean;
  paused: boolean;
  setPaused: (paused: boolean) => void;
  /** Re-poll now (used by the stale-data retry action). */
  refresh: () => void;
}

const LIMIT = 500;

function isAbort(error: unknown): boolean {
  return error instanceof DOMException && error.name === "AbortError";
}

/**
 * Incremental log tail: the first fetch fills the ring, later polls ask for
 * everything after the last sequence number. Polling stops while paused and
 * waits while the tab is hidden. The buffer is capped like the server ring.
 */
export function useLogTail(enabled: boolean, intervalMs: number): LogTail {
  const [lines, setLines] = useState<LogLine[]>([]);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);
  const [overflow, setOverflow] = useState(false);
  const [paused, setPaused] = useState(false);
  const seqRef = useRef<number | null>(null);
  const runnerRef = useRef<(() => void) | null>(null);

  useEffect(() => {
    if (!enabled || paused) {
      return;
    }
    let cancelled = false;
    let timer: number | null = null;
    let inFlight = false;
    let controller: AbortController | null = null;

    function schedule() {
      if (cancelled || intervalMs <= 0) {
        return;
      }
      timer = window.setTimeout(() => {
        timer = null;
        void tick();
      }, intervalMs);
    }

    async function tick() {
      if (cancelled || inFlight) {
        return;
      }
      if (document.hidden) {
        schedule();
        return;
      }
      inFlight = true;
      controller = new AbortController();
      const since = seqRef.current;
      try {
        const result = await api.logs(since ?? undefined, controller.signal);
        if (!cancelled) {
          if (since === null) {
            seqRef.current = result.seq;
            setLines(result.lines.slice(-LIMIT));
            setOverflow(false);
          } else if (result.seq < since) {
            // The gateway restarted and its sequence counter reset. Re-read the
            // current ring instead of waiting for the new sequence to overtake
            // the old high-water mark.
            const fresh = await api.logs(undefined, controller.signal);
            if (!cancelled) {
              seqRef.current = fresh.seq;
              setLines(fresh.lines.slice(-LIMIT));
              setOverflow(false);
            }
          } else {
            const incoming = result.lines.filter((line) => line.seq > since);
            if (result.seq > since && result.seq - since > incoming.length) {
              setOverflow(true);
            }
            seqRef.current = Math.max(since, result.seq);
            if (incoming.length > 0) {
              setLines((current) => [...current, ...incoming].slice(-LIMIT));
            }
          }
          setError(null);
          setLoading(false);
        }
      } catch (caught) {
        if (!cancelled && !isAbort(caught)) {
          setError(errorMessage(caught));
          setLoading(false);
        }
      } finally {
        inFlight = false;
        controller = null;
        schedule();
      }
    }

    runnerRef.current = () => {
      if (cancelled) {
        return;
      }
      if (timer !== null) {
        window.clearTimeout(timer);
        timer = null;
      }
      if (!inFlight && !document.hidden) {
        void tick();
      }
    };

    const onVisibility = () => {
      if (cancelled) {
        return;
      }
      if (document.hidden) {
        if (timer !== null) {
          window.clearTimeout(timer);
          timer = null;
        }
      } else if (!inFlight) {
        void tick();
      }
    };

    document.addEventListener("visibilitychange", onVisibility);
    void tick();

    return () => {
      cancelled = true;
      if (timer !== null) {
        window.clearTimeout(timer);
      }
      controller?.abort();
      runnerRef.current = null;
      document.removeEventListener("visibilitychange", onVisibility);
    };
  }, [enabled, intervalMs, paused]);

  const setPausedStable = useCallback((next: boolean) => {
    setPaused(next);
  }, []);

  const refreshStable = useCallback(() => {
    runnerRef.current?.();
  }, []);

  return {
    lines,
    loading,
    error,
    overflow,
    paused,
    setPaused: setPausedStable,
    refresh: refreshStable,
  };
}
