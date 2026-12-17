import { useCallback, useEffect, useRef, useState } from "react";

import { errorMessage } from "../lib/errors";

export interface ApiResource<T> {
  data: T | null;
  error: string | null;
  loading: boolean;
  refresh: () => void;
}

function isAbort(error: unknown): boolean {
  return error instanceof DOMException && error.name === "AbortError";
}

/**
 * Loads one API resource, then polls it (when `intervalMs > 0`) without
 * overlapping requests. Polling pauses while the page is hidden. A failed poll
 * keeps the last good data and surfaces the error; the next tick retries.
 */
export function useApiResource<T>(
  load: (signal: AbortSignal) => Promise<T>,
  intervalMs = 0,
  enabled = true,
): ApiResource<T> {
  const loadRef = useRef(load);
  loadRef.current = load;
  const runnerRef = useRef<(() => void) | null>(null);
  const [data, setData] = useState<T | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [loading, setLoading] = useState(true);

  useEffect(() => {
    if (!enabled) {
      return;
    }
    let cancelled = false;
    let timer: number | null = null;
    let inFlight = false;
    let refreshQueued = false;
    let controller: AbortController | null = null;

    function schedule() {
      if (cancelled || intervalMs <= 0 || document.hidden) {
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
      try {
        const result = await loadRef.current(controller.signal);
        if (!cancelled) {
          setData(result);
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
        const queued = refreshQueued;
        refreshQueued = false;
        if (queued && !cancelled && !document.hidden) {
          void tick();
        } else {
          schedule();
        }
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
      if (inFlight) {
        refreshQueued = true;
      } else if (!document.hidden) {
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
  }, [enabled, intervalMs]);

  const refresh = useCallback(() => {
    runnerRef.current?.();
  }, []);

  return { data, error, loading, refresh };
}
