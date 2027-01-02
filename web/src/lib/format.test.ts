import { describe, expect, test } from "bun:test";

import {
  beijingDayString,
  formatBeijingShort,
  formatBeijingTime,
  formatNumber,
  formatRemaining,
  formatTokenCount,
  formatUptime,
  shortUid,
} from "./format";

describe("Beijing time formatting", () => {
  test("the calendar day is fixed to UTC+8, independent of the host zone", () => {
    // 16:30 UTC on the 16th is 00:30 on the 17th in Beijing.
    expect(beijingDayString(new Date("2026-12-16T16:30:00Z"))).toBe("2026-12-17");
    // 15:59 UTC is still 23:59 on the 16th in Beijing.
    expect(beijingDayString(new Date("2026-12-16T15:59:00Z"))).toBe("2026-12-16");
  });

  test("timestamps are rendered in Beijing time with the selected locale", () => {
    const epoch = Math.floor(Date.parse("2026-12-17T08:24:51Z") / 1000);
    expect(formatBeijingTime(epoch, "en")).toBe("16:24");
    expect(formatBeijingShort(epoch, "en")).toContain("Dec 17");
    expect(formatBeijingShort(epoch, "zh")).toContain("12月17日");
  });

  test("missing or zero timestamps render as a dash", () => {
    expect(formatBeijingShort(0, "en")).toBe("—");
    expect(formatBeijingTime(null, "zh")).toBe("—");
  });
});

describe("number, uptime and identifier formatting", () => {
  test("credits keep two decimal places with locale grouping", () => {
    expect(formatNumber(1616.36, "en")).toBe("1,616.36");
    expect(formatNumber(0, "en")).toBe("0.00");
  });

  test("token limits use compact units", () => {
    expect(formatTokenCount(1_000_000)).toBe("1M");
    expect(formatTokenCount(1_500_000)).toBe("1.5M");
    expect(formatTokenCount(960_000)).toBe("960K");
    expect(formatTokenCount(131_072)).toBe("131K");
    expect(formatTokenCount(4096)).toBe("4K");
    expect(formatTokenCount(0)).toBe("—");
    expect(formatTokenCount(null)).toBe("—");
  });

  test("uptime is broken into human units", () => {
    expect(formatUptime(4872, "en")).toBe("1h 21m");
    expect(formatUptime(4872, "zh")).toBe("1 小时 21 分");
    expect(formatUptime(12, "en")).toBe("12s");
    expect(formatUptime(-1, "en")).toBe("—");
  });

  test("remaining waits keep seconds visible so a countdown ticks", () => {
    expect(formatRemaining(0, "en")).toBe("0s");
    expect(formatRemaining(9, "en")).toBe("9s");
    expect(formatRemaining(61, "en")).toBe("1m 1s");
    expect(formatRemaining(3600, "en")).toBe("1h 0m 0s");
    expect(formatRemaining(3723, "en")).toBe("1h 2m 3s");
    expect(formatRemaining(90061, "en")).toBe("1d 1h 1m 1s");
    expect(formatRemaining(0, "zh")).toBe("0 秒");
    expect(formatRemaining(59, "zh")).toBe("59 秒");
    expect(formatRemaining(61, "zh")).toBe("1 分 1 秒");
    expect(formatRemaining(3723, "zh")).toBe("1 小时 2 分 3 秒");
    expect(formatRemaining(90061, "zh")).toBe("1 天 1 小时 1 分 1 秒");
  });

  test("remaining waits clamp negative and non-finite values to zero", () => {
    expect(formatRemaining(-12, "en")).toBe("0s");
    expect(formatRemaining(Number.NaN, "zh")).toBe("0 秒");
    expect(formatRemaining(Number.POSITIVE_INFINITY, "en")).toBe("0s");
  });

  test("uids keep their head and tail when shortened", () => {
    expect(shortUid("c8a1500f-c370-4353-a6ca-63c1c44d4ef4")).toBe("c8a1500f…4ef4");
    expect(shortUid("short-id")).toBe("short-id");
  });
});
