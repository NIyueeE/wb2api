import { describe, expect, test } from "bun:test";

import type { WelfareProgress } from "../api/types";
import { nextWelfareRetry, ROUTINES, routineStatuses, welfareDoneCount } from "./welfare";

const NOW = 1_800_000_000;

function progress(overrides: Partial<WelfareProgress> = {}): WelfareProgress {
  return { day: "2026-12-17", done: [], attempts: {}, ...overrides };
}

describe("welfare progress helpers", () => {
  test("five daily routines are always reported and growth stays out of the count", () => {
    const rows = routineStatuses(progress({ done: ["checkin", "growth"] }), "2026-12-17", NOW);
    expect(rows.map((row) => row.name)).toEqual([...ROUTINES]);
    expect(ROUTINES).not.toContain("growth");
    expect(rows.find((row) => row.name === "checkin")?.status).toBe("done");
    expect(welfareDoneCount(progress({ done: ["growth"] }), "2026-12-17")).toBe(0);
  });

  test("yesterday's progress is not shown as today's", () => {
    const old = progress({ day: "2026-12-16", done: ["checkin", "activity"] });
    expect(welfareDoneCount(old, "2026-12-17")).toBe(0);
    expect(routineStatuses(old, "2026-12-17", NOW).every((row) => row.status === "idle")).toBe(
      true,
    );
    expect(nextWelfareRetry(old, "2026-12-17")).toBeNull();
  });

  test("completed routines win over stale attempts and count toward the total", () => {
    const current = progress({
      done: ["checkin", "activity"],
      attempts: {
        checkin: { lastAt: NOW - 60, failures: 3, nextAt: NOW + 600 },
        travel: { lastAt: NOW - 60, failures: 1, nextAt: NOW + 600 },
      },
    });
    expect(welfareDoneCount(current, "2026-12-17")).toBe(2);
    const rows = routineStatuses(current, "2026-12-17", NOW);
    expect(rows.find((row) => row.name === "checkin")?.status).toBe("done");
    const travel = rows.find((row) => row.name === "travel");
    expect(travel?.status).toBe("retry");
    expect(travel?.dueNow).toBe(false);
    expect(travel?.attempt?.failures).toBe(1);
  });

  test("the earliest retry is the one surfaced", () => {
    const current = progress({
      attempts: {
        travel: { lastAt: NOW, failures: 1, nextAt: NOW + 900 },
        activity: { lastAt: NOW, failures: 1, nextAt: NOW + 300 },
        growth: { lastAt: NOW, failures: 1, nextAt: NOW + 60 },
      },
    });
    const retry = nextWelfareRetry(current, "2026-12-17");
    expect(retry?.name).toBe("activity");
    expect(retry?.attempt.nextAt).toBe(NOW + 300);
  });

  test("an attempt whose backoff elapsed is due now", () => {
    const current = progress({
      attempts: { travel: { lastAt: NOW - 400, failures: 1, nextAt: NOW - 10 } },
    });
    const travel = routineStatuses(current, "2026-12-17", NOW).find((row) => row.name === "travel");
    expect(travel?.status).toBe("retry");
    expect(travel?.dueNow).toBe(true);
  });
});
