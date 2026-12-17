import type { TaskDisposition, TaskRecord } from "../api/types";
import type { TranslationKey } from "../i18n/messages";

export type TaskViewStatus =
  | "claimed"
  | "ready"
  | "manual"
  | "desktop"
  | "unknown"
  | "expired"
  | "retired"
  | "locked"
  | "pending"
  | "active";

const STATUS_KEYS: Record<TaskViewStatus, TranslationKey> = {
  claimed: "tasks.status.claimed",
  ready: "tasks.status.ready",
  manual: "tasks.status.manual",
  desktop: "tasks.status.desktop",
  unknown: "tasks.status.unknown",
  expired: "tasks.status.expired",
  retired: "tasks.status.retired",
  locked: "tasks.status.locked",
  pending: "tasks.status.pending",
  active: "tasks.status.active",
};

const DISPOSITION_KEYS: Record<TaskDisposition, TranslationKey> = {
  auto: "tasks.disposition.auto",
  desktop: "tasks.disposition.desktop",
  manual: "tasks.disposition.manual",
  unknown: "tasks.disposition.unknown",
};

const STATUS_ORDER: Record<TaskViewStatus, number> = {
  ready: 0,
  desktop: 1,
  manual: 2,
  pending: 3,
  active: 4,
  unknown: 5,
  locked: 6,
  expired: 7,
  retired: 8,
  claimed: 9,
};

/** The operator-facing state of one task, combining upstream and local facts. */
export function taskViewStatus(entry: TaskRecord, nowSecs: number): TaskViewStatus {
  // A local claim is terminal even when a stale scan still reports the old
  // upstream status; the backend preserves claimedAt for exactly that case.
  if (entry.status === "claimed" || entry.claimedAt !== null) {
    return "claimed";
  }
  // Expiry and retirement are facts about the campaign, not about how it would
  // have to be completed. They must win over manual/unknown/locked so retired
  // work does not stay in the active and "needs attention" counts forever.
  if (entry.validEnd !== null && entry.validEnd <= nowSecs) {
    return "expired";
  }
  if (!entry.present) {
    return "retired";
  }
  if (entry.locked) {
    return "locked";
  }
  if (entry.status === "completed" || entry.progress >= entry.target) {
    return "ready";
  }
  if (entry.disposition === "manual") {
    return "manual";
  }
  if (entry.disposition === "unknown") {
    return "unknown";
  }
  if (entry.disposition === "desktop") {
    return "desktop";
  }
  if (entry.status === "not_accepted") {
    return "pending";
  }
  return "active";
}

export function taskStatusKey(status: TaskViewStatus): TranslationKey {
  return STATUS_KEYS[status];
}

export function taskDispositionKey(disposition: TaskDisposition): TranslationKey {
  return DISPOSITION_KEYS[disposition];
}

export interface TaskCounts {
  active: number;
  manual: number;
  claimed: number;
}

/** Counts for the account's task header. */
export function taskCounts(entries: readonly TaskRecord[], nowSecs: number): TaskCounts {
  const counts: TaskCounts = { active: 0, manual: 0, claimed: 0 };
  for (const entry of entries) {
    const status = taskViewStatus(entry, nowSecs);
    if (status === "claimed") {
      counts.claimed += 1;
      continue;
    }
    if (status === "expired" || status === "retired") {
      continue;
    }
    counts.active += 1;
    if (status === "manual" || status === "desktop" || status === "unknown") {
      counts.manual += 1;
    }
  }
  return counts;
}

export interface TaskHistoryCounts {
  claimed: number;
  expired: number;
  retired: number;
}

/** Counts for the collapsed history group. */
export function taskHistoryCounts(
  entries: readonly TaskRecord[],
  nowSecs: number,
): TaskHistoryCounts {
  const counts: TaskHistoryCounts = { claimed: 0, expired: 0, retired: 0 };
  for (const entry of entries) {
    const status = taskViewStatus(entry, nowSecs);
    if (status === "claimed") {
      counts.claimed += 1;
    } else if (status === "expired") {
      counts.expired += 1;
    } else if (status === "retired") {
      counts.retired += 1;
    }
  }
  return counts;
}

export interface TaskEntrySections {
  active: TaskRecord[];
  history: TaskRecord[];
}

/** Splits sorted tasks into the active list and the collapsed history. */
export function splitTaskEntries(
  entries: readonly TaskRecord[],
  nowSecs: number,
): TaskEntrySections {
  const active: TaskRecord[] = [];
  const history: TaskRecord[] = [];
  for (const entry of sortTaskEntries(entries, nowSecs)) {
    const status = taskViewStatus(entry, nowSecs);
    if (status === "claimed" || status === "expired" || status === "retired") {
      history.push(entry);
    } else {
      active.push(entry);
    }
  }
  return { active, history };
}

/** Active work first, then the soonest deadline, then history. */
export function sortTaskEntries(entries: readonly TaskRecord[], nowSecs: number): TaskRecord[] {
  return [...entries].sort((left, right) => {
    const byStatus =
      STATUS_ORDER[taskViewStatus(left, nowSecs)] - STATUS_ORDER[taskViewStatus(right, nowSecs)];
    if (byStatus !== 0) {
      return byStatus;
    }
    const leftDeadline = left.validEnd ?? Number.POSITIVE_INFINITY;
    const rightDeadline = right.validEnd ?? Number.POSITIVE_INFINITY;
    if (leftDeadline !== rightDeadline) {
      return leftDeadline - rightDeadline;
    }
    if (left.claimedAt !== right.claimedAt) {
      return (right.claimedAt ?? 0) - (left.claimedAt ?? 0);
    }
    return right.lastSeenAt - left.lastSeenAt;
  });
}
