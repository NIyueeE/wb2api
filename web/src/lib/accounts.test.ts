import { describe, expect, test } from "bun:test";

import type { AccountSummary } from "../api/types";
import { accountNeedsRelogin, accountNeedsRenewalWarning, classifyAccountState } from "./accounts";

const summary = (state: string): AccountSummary =>
  ({ ready: false, enabled: true, state }) as AccountSummary;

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
