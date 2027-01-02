import { describe, expect, test } from "bun:test";

import type { AccountSummary } from "../api/types";
import {
  accountCanRunWelfare,
  accountNeedsRelogin,
  accountNeedsRenewalWarning,
  classifyAccountState,
} from "./accounts";

const summary = (state: string): AccountSummary =>
  ({ ready: false, enabled: true, state }) as AccountSummary;

const NOW = 1_800_000_000;

const welfareAccount = (overrides: Partial<AccountSummary> = {}): AccountSummary => ({
  uid: "uid",
  nickname: "name",
  realm: "cn",
  product: "cli",
  enabled: true,
  tasksEnabled: true,
  personalWelfare: true,
  priority: 0,
  ready: true,
  state: "ready",
  cooldownUntil: 0,
  cooldownSecondsLeft: 0,
  restrictedUntil: 0,
  restrictedSecondsLeft: 0,
  modelCooldowns: [],
  modelQuotas: [],
  expiresAt: 0,
  hasRefreshToken: true,
  lastCheckin: "",
  lastActivityReport: "",
  lastError: "",
  source: "device",
  welfare: { day: "", done: [], attempts: {} },
  tasks: {
    entries: [],
    scan: { lastAt: 0, lastOk: true, nextAt: 0, failures: 0, lastError: "" },
  },
  ...overrides,
});

describe("account states", () => {
  test("an expired login or access token asks for a fresh sign-in", () => {
    expect(
      classifyAccountState(summary("login expired — sign in again with POST /admin/login")),
    ).toBe("loginExpired");
    expect(classifyAccountState(summary("access token expired"))).toBe("tokenExpired");
    expect(accountNeedsRelogin("loginExpired")).toBe(true);
    expect(accountNeedsRelogin("tokenExpired")).toBe(true);
    expect(accountNeedsRelogin("cooling")).toBe(false);
  });

  test("a ready or disabled account does not ask for a sign-in", () => {
    const ready = { ready: true, enabled: true, state: "ready" } as AccountSummary;
    expect(accountNeedsRelogin(classifyAccountState(ready))).toBe(false);
    const disabled = { ready: false, enabled: false, state: "disabled" } as AccountSummary;
    expect(accountNeedsRelogin(classifyAccountState(disabled))).toBe(false);
  });

  test("an account without a refresh token warns before it expires", () => {
    const noRefresh = {
      ready: true,
      enabled: true,
      state: "ready",
      hasRefreshToken: false,
    } as AccountSummary;
    expect(accountNeedsRenewalWarning(noRefresh)).toBe(true);
    const withRefresh = {
      ready: true,
      enabled: true,
      state: "ready",
      hasRefreshToken: true,
    } as AccountSummary;
    expect(accountNeedsRenewalWarning(withRefresh)).toBe(false);
  });

  test("an already expired login relies on the sign-in notice instead", () => {
    const loginExpired = {
      ready: false,
      enabled: true,
      state: "login expired — sign in again with POST /admin/login",
      hasRefreshToken: false,
    } as AccountSummary;
    expect(accountNeedsRenewalWarning(loginExpired)).toBe(false);
    const tokenExpired = {
      ready: false,
      enabled: true,
      state: "access token expired",
      hasRefreshToken: false,
    } as AccountSummary;
    expect(accountNeedsRenewalWarning(tokenExpired)).toBe(false);
  });
});

describe("manual welfare eligibility", () => {
  test("ready and dispatch-disabled personal task-enabled accounts are runnable", () => {
    expect(accountCanRunWelfare(welfareAccount(), NOW)).toBe(true);
    expect(
      accountCanRunWelfare(
        welfareAccount({ ready: false, enabled: false, state: "disabled" }),
        NOW,
      ),
    ).toBe(true);
  });

  test("non-personal or task-disabled accounts are not runnable", () => {
    expect(accountCanRunWelfare(welfareAccount({ personalWelfare: false }), NOW)).toBe(false);
    expect(accountCanRunWelfare(welfareAccount({ tasksEnabled: false }), NOW)).toBe(false);
  });

  test("dead logins, restrictions and cooldowns block a run", () => {
    const loginExpired = welfareAccount({
      ready: false,
      state: "login expired — sign in again with POST /admin/login",
    });
    expect(accountCanRunWelfare(loginExpired, NOW)).toBe(false);
    const restricted = welfareAccount({
      ready: false,
      state: "restricted by upstream for 30s",
      restrictedUntil: NOW + 30,
      restrictedSecondsLeft: 30,
    });
    expect(accountCanRunWelfare(restricted, NOW)).toBe(false);
    const cooling = welfareAccount({
      ready: false,
      state: "cooling down for 20s",
      cooldownUntil: NOW + 20,
      cooldownSecondsLeft: 20,
    });
    expect(accountCanRunWelfare(cooling, NOW)).toBe(false);
    // A dispatch-disabled account still reports its cooldown deadline.
    const disabledCooling = welfareAccount({
      ready: false,
      enabled: false,
      state: "disabled",
      cooldownUntil: NOW + 20,
      cooldownSecondsLeft: 20,
    });
    expect(accountCanRunWelfare(disabledCooling, NOW)).toBe(false);
  });

  test("an expired access token needs a refresh token to stay runnable", () => {
    const withRefresh = welfareAccount({
      ready: false,
      state: "access token expired",
      hasRefreshToken: true,
    });
    expect(accountCanRunWelfare(withRefresh, NOW)).toBe(true);
    const withoutRefresh = welfareAccount({
      ready: false,
      state: "access token expired",
      hasRefreshToken: false,
    });
    expect(accountCanRunWelfare(withoutRefresh, NOW)).toBe(false);
    const expiredByDeadline = welfareAccount({
      ready: false,
      state: "disabled",
      enabled: false,
      expiresAt: NOW - 10,
      hasRefreshToken: false,
    });
    expect(accountCanRunWelfare(expiredByDeadline, NOW)).toBe(false);
  });

  test("an unknown unavailable state (for example no access token) is not runnable", () => {
    expect(
      accountCanRunWelfare(welfareAccount({ ready: false, state: "no access token" }), NOW),
    ).toBe(false);
  });
});
