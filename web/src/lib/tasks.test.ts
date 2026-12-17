import { describe, expect, test } from "bun:test";

import type { TaskRecord } from "../api/types";
import {
  sortTaskEntries,
  splitTaskEntries,
  taskCounts,
  taskHistoryCounts,
  taskViewStatus,
} from "./tasks";

const NOW = 1_800_000_000;

function task(overrides: Partial<TaskRecord> = {}): TaskRecord {
  return {
    code: "first_buddy",
    title: "领取一只 Buddy",
    description: "新建 1 个任务并发起对话。",
    reward: 300,
    target: 1,
    progress: 0,
    status: "accepted",
    taskType: "single",
    disposition: "auto",
    jumpUrl: "workbuddy://chat",
    validStart: null,
    validEnd: null,
    locked: false,
    present: true,
    firstSeenAt: NOW - 100,
    lastSeenAt: NOW,
    claimedAt: null,
    ...overrides,
  };
}

describe("activity task helpers", () => {
  test("a claimed task wins over every other state", () => {
    expect(taskViewStatus(task({ status: "claimed", claimedAt: NOW }), NOW)).toBe("claimed");
    expect(taskViewStatus(task({ claimedAt: NOW - 10, present: false }), NOW)).toBe("claimed");
    expect(taskViewStatus(task({ status: "claimed", present: false, locked: true }), NOW)).toBe(
      "claimed",
    );
  });

  test("manual, desktop, unknown, expired and retired states are distinct", () => {
    expect(taskViewStatus(task({ disposition: "manual" }), NOW)).toBe("manual");
    expect(taskViewStatus(task({ disposition: "desktop" }), NOW)).toBe("desktop");
    expect(taskViewStatus(task({ disposition: "unknown" }), NOW)).toBe("unknown");
    expect(taskViewStatus(task({ validEnd: NOW - 1 }), NOW)).toBe("expired");
    expect(taskViewStatus(task({ present: false }), NOW)).toBe("retired");
    expect(taskViewStatus(task({ locked: true }), NOW)).toBe("locked");
  });

  test("expiry, retirement and locks win over manual and unknown dispositions", () => {
    expect(taskViewStatus(task({ disposition: "manual", validEnd: NOW - 1 }), NOW)).toBe("expired");
    expect(taskViewStatus(task({ disposition: "unknown", present: false }), NOW)).toBe("retired");
    expect(taskViewStatus(task({ disposition: "manual", present: false }), NOW)).toBe("retired");
    expect(
      taskViewStatus(task({ disposition: "desktop", present: false, locked: true }), NOW),
    ).toBe("retired");
    expect(taskViewStatus(task({ disposition: "manual", locked: true }), NOW)).toBe("locked");
  });

  test("expired and retired manual work is not counted as active", () => {
    const entries = [
      task({ code: "expired-manual", disposition: "manual", validEnd: NOW - 1 }),
      task({ code: "retired-unknown", disposition: "unknown", present: false }),
      task({ code: "ready", status: "completed", progress: 1 }),
    ];
    expect(taskCounts(entries, NOW)).toEqual({ active: 1, manual: 0, claimed: 0 });
  });

  test("completed and ready tasks sort before history", () => {
    const entries = [
      task({ code: "old", status: "claimed", claimedAt: NOW - 10 }),
      task({ code: "expired", validEnd: NOW - 1 }),
      task({ code: "ready", status: "completed", progress: 1 }),
      task({ code: "pending", status: "not_accepted" }),
    ];
    expect(sortTaskEntries(entries, NOW).map((entry) => entry.code)).toEqual([
      "ready",
      "pending",
      "expired",
      "old",
    ]);
    expect(taskCounts(entries, NOW)).toEqual({ active: 2, manual: 0, claimed: 1 });
  });

  test("a completed manual task becomes claimable", () => {
    expect(
      taskViewStatus(
        task({ disposition: "manual", status: "completed", progress: 1, target: 1 }),
        NOW,
      ),
    ).toBe("ready");
    expect(taskViewStatus(task({ disposition: "manual", status: "completed" }), NOW)).toBe("ready");
  });

  test("split keeps active tasks separate from collapsed history", () => {
    const entries = [
      task({ code: "active" }),
      task({ code: "ready", status: "completed", progress: 1 }),
      task({ code: "claimed", status: "claimed", claimedAt: NOW - 5 }),
      task({ code: "expired", validEnd: NOW - 1 }),
      task({ code: "retired", present: false }),
    ];
    const sections = splitTaskEntries(entries, NOW);
    expect(sections.active.map((entry) => entry.code)).toEqual(["ready", "active"]);
    expect(sections.history.map((entry) => entry.code)).toEqual(["expired", "retired", "claimed"]);
    expect(taskHistoryCounts(entries, NOW)).toEqual({ claimed: 1, expired: 1, retired: 1 });
  });
});
