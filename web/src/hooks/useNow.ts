import { useEffect, useState } from "react";

/**
 * The current Unix time in whole seconds, refreshed on a one-second cadence
 * while enabled. Countdowns derived from it keep ticking between the slower
 * API polls; disabling pauses the timer (for example while a drawer is shut).
 */
export function useNow(enabled = true): number {
  const [nowSecs, setNowSecs] = useState(() => Math.floor(Date.now() / 1000));

  useEffect(() => {
    if (!enabled) {
      return;
    }
    const sync = () => setNowSecs(Math.floor(Date.now() / 1000));
    sync();
    const timer = window.setInterval(sync, 1000);
    // A background tab throttles timers; resync as soon as it is visible again.
    document.addEventListener("visibilitychange", sync);
    return () => {
      window.clearInterval(timer);
      document.removeEventListener("visibilitychange", sync);
    };
  }, [enabled]);

  return nowSecs;
}
