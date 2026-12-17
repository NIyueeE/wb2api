import { PanelBottom } from "lucide-react";

import type { LogLine, Stats } from "../api/types";
import { Button } from "../components/ui";
import { useI18n } from "../i18n";
import { cx } from "../lib/cx";

export interface StatusBarProps {
  stats: Stats | null;
  throttleCount: number;
  latestLog: LogLine | null;
  onOpenDiagnostics: () => void;
}

export function StatusBar({
  stats,
  throttleCount,
  latestLog,
  onOpenDiagnostics,
}: StatusBarProps) {
  const { t } = useI18n();
  const levelClass = latestLog?.level.toUpperCase() ?? "";
  return (
    <footer className="statusbar">
      <div className="statusbar-inner">
        <div className="statusbar-left">
          <span className="live-indicator">
            <span className="live-dot" aria-hidden="true" />
            {t("diag.live")}
          </span>
          <span className="status-metric">
            {stats
              ? t("status.inFlight", { count: stats.inFlight })
              : t("diag.inFlight")}
          </span>
          <span className="status-metric">
            {stats
              ? t("status.failures", { count: stats.failures })
              : t("diag.failures")}
          </span>
          <span className="status-metric">
            {t("status.cooling", { count: throttleCount })}
          </span>
          {latestLog ? (
            <span className="log-preview" title={latestLog.message}>
              <span className="log-time mono">{latestLog.iso.slice(0, 8)}</span>
              <span
                className={cx(
                  "log-level",
                  levelClass === "WARN" && "is-warn",
                  (levelClass === "ERROR" || levelClass === "FATAL") && "is-error",
                )}
              >
                {latestLog.level}
              </span>
              <span className="log-text">{latestLog.message}</span>
            </span>
          ) : (
            <span className="log-preview log-preview-empty">{t("diag.noLogs")}</span>
          )}
        </div>
        <Button
          variant="ghost"
          size="sm"
          className="statusbar-action"
          onClick={onOpenDiagnostics}
        >
          <PanelBottom size={13} aria-hidden="true" />
          {t("diag.title")}
        </Button>
      </div>
    </footer>
  );
}
