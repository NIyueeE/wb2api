import { AlertTriangle } from "lucide-react";

import type { LogLine, Stats } from "../api/types";
import { AccountsCard, type AccountsCardProps } from "../features/AccountsCard";
import { KeysCard, type KeysCardProps } from "../features/KeysCard";
import { OverviewCard } from "../features/OverviewCard";
import { SettingsCard, type SettingsCardProps } from "../features/SettingsCard";
import { useI18n } from "../i18n";
import { accountDisplayName } from "../lib/accounts";
import { StatusBar } from "./StatusBar";
import { TopBar } from "./TopBar";

export interface ConsoleProps {
  version: string | null;
  apiOpen: boolean | null;
  accounts: AccountsCardProps;
  keys: KeysCardProps;
  settings: SettingsCardProps;
  stats: Stats | null;
  statsError: string | null;
  throttleCount: number;
  restrictionHoldSecs: number | null;
  clearingRestrictionHold: boolean;
  onClearRestrictionHold: () => void;
  latestLog: LogLine | null;
  onChangePassword: () => void;
  onSignOut: () => void;
  onOpenDiagnostics: () => void;
  stale?: boolean;
  onRetryStale?: () => void;
}

export function Console({
  version,
  apiOpen,
  accounts,
  keys,
  settings,
  stats,
  statsError,
  throttleCount,
  restrictionHoldSecs,
  clearingRestrictionHold,
  onClearRestrictionHold,
  latestLog,
  onChangePassword,
  onSignOut,
  onOpenDiagnostics,
  stale = false,
  onRetryStale,
}: ConsoleProps) {
  const { t } = useI18n();
  const accountNames: Record<string, string> = {};
  for (const account of accounts.accounts) {
    accountNames[account.uid] = accountDisplayName(account);
  }

  return (
    <div className="app-shell">
      <TopBar
        version={version}
        apiOpen={apiOpen}
        onChangePassword={onChangePassword}
        onSignOut={onSignOut}
      />
      {stale ? (
        <div className="stale-bar" role="status">
          <AlertTriangle size={13} aria-hidden="true" />
          <span>{t("errors.stale")}</span>
          {onRetryStale ? (
            <button type="button" className="stale-retry" onClick={onRetryStale}>
              {t("common.retry")}
            </button>
          ) : null}
        </div>
      ) : null}
      {restrictionHoldSecs !== null && restrictionHoldSecs > 0 ? (
        <div className="hold-bar" role="alert">
          <AlertTriangle size={13} aria-hidden="true" />
          <span>{t("settings.holdActive", { seconds: restrictionHoldSecs })}</span>
          <button
            type="button"
            className="hold-clear"
            disabled={clearingRestrictionHold}
            onClick={onClearRestrictionHold}
          >
            {clearingRestrictionHold ? t("common.saving") : t("settings.holdClear")}
          </button>
        </div>
      ) : null}
      <main className="workspace">
        <div className="workspace-col workspace-main">
          <AccountsCard {...accounts} />
        </div>
        <div className="workspace-col workspace-side">
          <KeysCard {...keys} />
          <SettingsCard {...settings} />
          <OverviewCard stats={stats} statsError={statsError} accountNames={accountNames} />
        </div>
      </main>
      <StatusBar
        stats={stats}
        throttleCount={throttleCount}
        latestLog={latestLog}
        onOpenDiagnostics={onOpenDiagnostics}
      />
    </div>
  );
}
