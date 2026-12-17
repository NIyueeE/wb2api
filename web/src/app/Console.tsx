import { AlertTriangle } from "lucide-react";

import type { LogLine, Stats } from "../api/types";
import { AccountsCard, type AccountsCardProps } from "../features/AccountsCard";
import { KeysCard, type KeysCardProps } from "../features/KeysCard";
import { SettingsCard, type SettingsCardProps } from "../features/SettingsCard";
import { TaskCenterCard, type TaskCenterCardProps } from "../features/TaskCenterCard";
import { useI18n } from "../i18n";
import { StatusBar } from "./StatusBar";
import { TopBar } from "./TopBar";

export interface ConsoleProps {
  version: string | null;
  apiOpen: boolean | null;
  accounts: AccountsCardProps;
  taskCenter: TaskCenterCardProps;
  keys: KeysCardProps;
  settings: SettingsCardProps;
  stats: Stats | null;
  throttleCount: number;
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
  taskCenter,
  keys,
  settings,
  stats,
  throttleCount,
  latestLog,
  onChangePassword,
  onSignOut,
  onOpenDiagnostics,
  stale = false,
  onRetryStale,
}: ConsoleProps) {
  const { t } = useI18n();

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
      <main className="workspace">
        <div className="workspace-col workspace-main">
          <AccountsCard {...accounts} />
          <TaskCenterCard {...taskCenter} />
        </div>
        <div className="workspace-col workspace-side">
          <KeysCard {...keys} />
          <SettingsCard {...settings} />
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
