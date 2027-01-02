import type { AccountSummary } from "../api/types";
import type { TranslationKey } from "../i18n/messages";
import { remainingSeconds } from "./quota";

export type AccountStateKind =
  "ready" | "disabled" | "loginExpired" | "tokenExpired" | "restricted" | "cooling" | "unknown";

const STATE_KEYS: Record<AccountStateKind, TranslationKey> = {
  ready: "accounts.state.ready",
  disabled: "accounts.state.disabled",
  loginExpired: "accounts.state.loginExpired",
  tokenExpired: "accounts.state.tokenExpired",
  restricted: "accounts.state.restricted",
  cooling: "accounts.state.cooling",
  unknown: "accounts.state.unknown",
};

export function classifyAccountState(account: AccountSummary): AccountStateKind {
  if (account.ready) {
    return "ready";
  }
  if (!account.enabled) {
    return "disabled";
  }
  const state = account.state.toLowerCase();
  if (state.includes("login expired") || state.includes("sign in again")) {
    return "loginExpired";
  }
  if (state.includes("access token expired")) {
    return "tokenExpired";
  }
  if (state.startsWith("restricted")) {
    return "restricted";
  }
  if (state.startsWith("cooling")) {
    return "cooling";
  }
  return "unknown";
}

export function accountStateLabelKey(kind: AccountStateKind): TranslationKey {
  return STATE_KEYS[kind];
}

export function accountStateTone(kind: AccountStateKind): "green" | "neutral" | "warn" | "danger" {
  switch (kind) {
    case "ready":
      return "green";
    case "disabled":
      return "neutral";
    case "restricted":
      return "danger";
    case "loginExpired":
    case "tokenExpired":
    case "cooling":
    case "unknown":
      return "warn";
  }
}

export function accountDisplayName(account: AccountSummary): string {
  return account.nickname || account.uid;
}

/** Whether an account state is recoverable only by signing in again. */
export function accountNeedsRelogin(kind: AccountStateKind): boolean {
  return kind === "loginExpired" || kind === "tokenExpired";
}

/**
 * Whether an account should warn that it cannot renew its credential.
 *
 * An imported credential without a refresh token serves only until its access
 * token expires; after that only a fresh sign-in recovers it. Once the login
 * is already expired the re-login notice explains the same thing, so the two
 * warnings are not stacked.
 */
export function accountNeedsRenewalWarning(account: AccountSummary): boolean {
  return account.hasRefreshToken === false && !accountNeedsRelogin(classifyAccountState(account));
}

/**
 * Whether a manual welfare run may target this account.
 *
 * Mirrors the gateway's candidate rule: personal welfare, tasks enabled, no
 * dead login, no active restriction or cooldown, and a refresh token when the
 * access token has already expired (the gateway renews it before the run). A
 * dispatch-disabled account may still run welfare.
 *
 * The summary cannot distinguish a dead login from a plain disabled switch on
 * a dispatch-disabled account (the gateway reports only one state string), so
 * that combination is accepted here and still refused by the server.
 */
export function accountCanRunWelfare(
  account: AccountSummary,
  nowSecs: number = Math.floor(Date.now() / 1000),
): boolean {
  if (!account.personalWelfare || !account.tasksEnabled) {
    return false;
  }
  if (remainingSeconds(account.cooldownUntil, account.cooldownSecondsLeft, nowSecs) > 0) {
    return false;
  }
  if (remainingSeconds(account.restrictedUntil, account.restrictedSecondsLeft, nowSecs) > 0) {
    return false;
  }
  const kind = classifyAccountState(account);
  if (kind === "loginExpired" || kind === "unknown") {
    return false;
  }
  const accessExpired = account.expiresAt > 0 && account.expiresAt <= nowSecs;
  if ((kind === "tokenExpired" || accessExpired) && account.hasRefreshToken !== true) {
    return false;
  }
  return true;
}
