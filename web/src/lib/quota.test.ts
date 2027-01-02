import { describe, expect, test } from "bun:test";

import { en, type TranslationKey, zh } from "../i18n/messages";
import type { Lang } from "./format";
import { quotaResetLabel, quotaResetState, remainingSeconds } from "./quota";

function translate(lang: Lang) {
  const table = lang === "zh" ? zh : en;
  return (key: TranslationKey, vars?: Record<string, string | number>): string => {
    const template = table[key];
    if (!vars) {
      return template;
    }
    return template.replace(/\{(\w+)\}/g, (match, name: string) =>
      Object.hasOwn(vars, name) ? String(vars[name]) : match,
    );
  };
}

describe("quota reset state", () => {
  test("a missing or non-positive reset time is unknown", () => {
    expect(quotaResetState(0, 1_000)).toEqual({ kind: "unknown" });
    expect(quotaResetState(-5, 1_000)).toEqual({ kind: "unknown" });
    expect(quotaResetState(null, 1_000)).toEqual({ kind: "unknown" });
    expect(quotaResetState(Number.NaN, 1_000)).toEqual({ kind: "unknown" });
  });

  test("a reset in the past or exactly now is due, never negative", () => {
    expect(quotaResetState(1_000, 1_000)).toEqual({ kind: "due" });
    expect(quotaResetState(900, 1_000)).toEqual({ kind: "due" });
  });

  test("a future reset reports the remaining seconds, rounded up", () => {
    expect(quotaResetState(1_090, 1_000)).toEqual({ kind: "remaining", seconds: 90 });
    expect(quotaResetState(1_000.2, 1_000)).toEqual({ kind: "remaining", seconds: 1 });
  });
});

describe("quota reset labels", () => {
  // 14:03 UTC is 22:03 in Beijing.
  const resetAt = Math.floor(Date.parse("2026-12-17T14:03:00Z") / 1000);

  test("zh names the wait and keeps the Beijing reset time as secondary info", () => {
    expect(quotaResetLabel({ resetAt }, resetAt - 3723, "zh", translate("zh"))).toBe(
      "将在 1 小时 2 分 3 秒后重置（22:03）",
    );
  });

  test("en names the wait and keeps the Beijing reset time as secondary info", () => {
    expect(quotaResetLabel({ resetAt }, resetAt - 3723, "en", translate("en"))).toBe(
      "Resets in 1h 2m 3s (22:03)",
    );
  });

  test("a passed reset renders the due state instead of a negative wait", () => {
    expect(quotaResetLabel({ resetAt }, resetAt, "zh", translate("zh"))).toBe("即将重置");
    expect(quotaResetLabel({ resetAt }, resetAt + 10, "en", translate("en"))).toBe("Resets now");
  });

  test("an unknown reset time is named instead of showing a bogus clock", () => {
    expect(quotaResetLabel({ resetAt: 0 }, 1_000, "zh", translate("zh"))).toBe("重置时间未知");
    expect(quotaResetLabel({ resetAt: 0 }, 1_000, "en", translate("en"))).toBe(
      "Reset time unknown",
    );
  });
});

describe("remaining seconds for cooldowns", () => {
  test("a deadline ticks live from the clock and clamps at zero", () => {
    expect(remainingSeconds(1_060, 999, 1_000)).toBe(60);
    expect(remainingSeconds(1_060, 999, 1_059)).toBe(1);
    expect(remainingSeconds(1_060, 999, 1_060)).toBe(0);
    expect(remainingSeconds(1_060, 999, 2_000)).toBe(0);
  });

  test("an absent deadline falls back to the reported seconds", () => {
    expect(remainingSeconds(0, 42, 1_000)).toBe(42);
    expect(remainingSeconds(undefined, -3, 1_000)).toBe(0);
  });
});
