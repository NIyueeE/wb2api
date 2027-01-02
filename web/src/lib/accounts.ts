import type { AccountSummary } from "../api/types";
import type { TranslationKey } from "../i18n/messages";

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
