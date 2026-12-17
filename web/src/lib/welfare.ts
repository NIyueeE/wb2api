import type { RoutineName, WelfareAttempt, WelfareProgress } from "../api/types";
import type { TranslationKey } from "../i18n/messages";

/**
 * The daily routines shown in "today's welfare".
 *
 * Growth tasks are account-lifetime campaigns with their own ledger and
 * scanner; they are not part of the daily count or the daily run dialog.
 */
export const ROUTINES: readonly RoutineName[] = ["checkin", "activity", "travel", "box", "butler"];

export const ROUTINE_KEYS: Record<RoutineName, TranslationKey> = {
  checkin: "routine.checkin",
  activity: "routine.activity",
  growth: "routine.growth",
  travel: "routine.travel",
  box: "routine.box",
  butler: "routine.butler",
};

export interface RoutineStatus {
  name: RoutineName;
  status: "done" | "retry" | "idle";
  attempt?: WelfareAttempt;
  dueNow?: boolean;
}

/** Splits one account's progress into the five daily routines. */
export function routineStatuses(
  progress: WelfareProgress | null | undefined,
  today: string,
  nowSecs: number,
): RoutineStatus[] {
  const current = progress && progress.day === today ? progress : null;
  const done = new Set(current?.done ?? []);
  return ROUTINES.map((name) => {
    if (done.has(name)) {
      return { name, status: "done" };
    }
    const attempt = current?.attempts?.[name];
    if (attempt) {
      return {
        name,
        status: "retry",
        attempt,
        dueNow: attempt.nextAt <= nowSecs,
      };
    }
    return { name, status: "idle" };
  });
}

/** How many routines finished on the current Beijing day. */
export function welfareDoneCount(
  progress: WelfareProgress | null | undefined,
  today: string,
): number {
  if (!progress || progress.day !== today) {
    return 0;
  }
  return ROUTINES.filter((name) => progress.done.includes(name)).length;
}

/** The first routine waiting to retry on the current day, if any. */
export function nextWelfareRetry(
  progress: WelfareProgress | null | undefined,
  today: string,
): { name: RoutineName; attempt: WelfareAttempt } | null {
  if (!progress || progress.day !== today) {
    return null;
  }
  let best: { name: RoutineName; attempt: WelfareAttempt } | null = null;
  for (const name of ROUTINES) {
    if (progress.done.includes(name)) {
      continue;
    }
    const attempt = progress.attempts[name];
    if (!attempt) {
      continue;
    }
    if (!best || attempt.nextAt < best.attempt.nextAt) {
      best = { name, attempt };
    }
  }
  return best;
}
