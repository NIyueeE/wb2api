import type { QuotaRow } from "../api/types";
import type { TranslationKey } from "../i18n/messages";
import { formatBeijingTime, formatRemaining, type Lang } from "./format";

/** The interpolation shape `useI18n().t` exposes. */
export type Translate = (key: TranslationKey, vars?: Record<string, string | number>) => string;

/** What a quota window's reset instant means relative to the current clock. */
export type QuotaResetState =
  { kind: "unknown" } | { kind: "due" } | { kind: "remaining"; seconds: number };

/** Classifies a quota reset instant without ever producing a negative wait. */
export function quotaResetState(
  resetAt: number | null | undefined,
  nowSecs: number,
): QuotaResetState {
  if (typeof resetAt !== "number" || !Number.isFinite(resetAt) || resetAt <= 0) {
    return { kind: "unknown" };
  }
  if (resetAt <= nowSecs) {
    return { kind: "due" };
  }
  return { kind: "remaining", seconds: Math.max(0, Math.ceil(resetAt - nowSecs)) };
}

/** A localized sentence for a quota reset: the wait first, the Beijing time second. */
export function quotaResetLabel(
  row: Pick<QuotaRow, "resetAt">,
  nowSecs: number,
  lang: Lang,
  t: Translate,
): string {
  const state = quotaResetState(row.resetAt, nowSecs);
  if (state.kind === "unknown") {
    return t("diag.quotaResetUnknown");
  }
  if (state.kind === "due") {
    return t("diag.quotaResetDue");
  }
  return t("diag.quotaReset", {
    duration: formatRemaining(state.seconds, lang),
    time: formatBeijingTime(row.resetAt, lang),
  });
}

/**
 * Seconds left until an absolute deadline, clamped at zero. When the deadline
 * is absent (zero or unset) the server-reported remaining seconds are used as
 * a static fallback.
 */
export function remainingSeconds(
  deadline: number | null | undefined,
  fallbackSeconds: number,
  nowSecs: number,
): number {
  if (typeof deadline === "number" && Number.isFinite(deadline) && deadline > 0) {
    return Math.max(0, Math.ceil(deadline - nowSecs));
  }
  return Number.isFinite(fallbackSeconds) ? Math.max(0, Math.ceil(fallbackSeconds)) : 0;
}
