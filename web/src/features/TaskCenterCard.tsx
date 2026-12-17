import { AlertCircle, CheckCircle2, Clock, RefreshCw } from "lucide-react";
import { useId } from "react";

import type { AccountSummary, TaskRecord, TaskScanState } from "../api/types";
import { Button, Chip } from "../components/ui";
import { useI18n } from "../i18n";
import { accountDisplayName } from "../lib/accounts";
import { cx } from "../lib/cx";
import { formatBeijingShort, formatBeijingTime, shortUid } from "../lib/format";
import {
  sortTaskEntries,
  type TaskViewStatus,
  taskCounts,
  taskDispositionKey,
  taskStatusKey,
  taskViewStatus,
} from "../lib/tasks";

export interface TaskCenterCardProps {
  accounts: AccountSummary[];
  /** Accounts with any in-flight action; used to disable their buttons. */
  pendingUids?: ReadonlySet<string>;
  /** Accounts whose task check is currently running. */
  checkingUids?: ReadonlySet<string>;
  onCheckTasks: (account: AccountSummary) => void;
}

function statusTone(status: TaskViewStatus): "green" | "warn" | "neutral" | "danger" {
  if (status === "claimed" || status === "ready") {
    return "green";
  }
  if (
    status === "manual" ||
    status === "desktop" ||
    status === "unknown" ||
    status === "pending" ||
    status === "active"
  ) {
    return "warn";
  }
  if (status === "expired" || status === "locked") {
    return "danger";
  }
  return "neutral";
}

function taskDeadline(entry: TaskRecord, lang: "zh" | "en", t: ReturnType<typeof useI18n>["t"]) {
  if (entry.validEnd === null) {
    return t("tasks.noDeadline");
  }
  return t("tasks.validUntil", { time: formatBeijingShort(entry.validEnd, lang) });
}

export function TaskCenterCard({
  accounts,
  pendingUids,
  checkingUids,
  onCheckTasks,
}: TaskCenterCardProps) {
  const { t, lang } = useI18n();
  const titleId = useId();
  const nowSecs = Math.floor(Date.now() / 1000);
  const taskAccounts = accounts.filter(
    (account) => account.personalWelfare && account.tasksEnabled,
  );
  const totalActive = taskAccounts.reduce(
    (sum, account) => sum + taskCounts(account.tasks.entries, nowSecs).active,
    0,
  );

  const scanText = (scan: TaskScanState) => {
    if (scan.lastAt === 0) {
      return t("tasks.scanNever");
    }
    const parts = [t("tasks.lastChecked", { time: formatBeijingTime(scan.lastAt, lang) })];
    if (!scan.lastOk && scan.failures > 0) {
      parts.push(t("tasks.scanFailed", { count: scan.failures }));
    }
    if (scan.nextAt > nowSecs) {
      parts.push(t("tasks.nextScan", { time: formatBeijingTime(scan.nextAt, lang) }));
    }
    return parts.join(" · ");
  };

  return (
    <section className="card task-center-card" aria-labelledby={titleId}>
      <header className="card-head">
        <div className="task-center-heading">
          <div className="title-line">
            <h2 id={titleId}>{t("tasks.title")}</h2>
            <span className="count-badge">{totalActive}</span>
          </div>
          <p className="section-note">{t("tasks.subtitle")}</p>
        </div>
      </header>

      {taskAccounts.length === 0 ? (
        <p className="task-empty">{t("tasks.empty")}</p>
      ) : (
        <div className="task-account-list">
          {taskAccounts.map((account) => {
            const entries = sortTaskEntries(account.tasks.entries, nowSecs);
            const counts = taskCounts(entries, nowSecs);
            const scan = account.tasks.scan;
            const busy = pendingUids?.has(account.uid) ?? false;
            const checking = checkingUids?.has(account.uid) ?? false;
            return (
              <div className="task-account" key={account.uid}>
                <div className="task-account-head">
                  <div className="task-account-title">
                    <strong>{accountDisplayName(account)}</strong>
                    <span className="task-account-uid mono">{shortUid(account.uid)}</span>
                    <span
                      className={cx(
                        "task-scan-note",
                        !scan.lastOk && scan.lastAt > 0 && "task-scan-failed",
                      )}
                      title={
                        scan.lastError ? `${t("tasks.lastError")}: ${scan.lastError}` : undefined
                      }
                    >
                      {!scan.lastOk && scan.lastAt > 0 ? (
                        <AlertCircle size={12} aria-hidden="true" />
                      ) : (
                        <Clock size={12} aria-hidden="true" />
                      )}
                      {scanText(scan)}
                      {scan.lastError ? (
                        <span className="visually-hidden">
                          {t("tasks.lastError")}: {scan.lastError}
                        </span>
                      ) : null}
                    </span>
                  </div>
                  <Button
                    size="sm"
                    variant="ghost"
                    disabled={busy}
                    onClick={() => onCheckTasks(account)}
                  >
                    <RefreshCw
                      size={12}
                      className={checking ? "spin" : undefined}
                      aria-hidden="true"
                    />
                    {checking ? t("tasks.checking") : t("tasks.check")}
                  </Button>
                </div>

                <div className="task-account-counts">
                  <span>{t("tasks.active", { count: counts.active })}</span>
                  <span>{t("tasks.manual", { count: counts.manual })}</span>
                  <span>{t("tasks.claimedCount", { count: counts.claimed })}</span>
                </div>

                {entries.length === 0 ? (
                  <p className="task-empty">{t("tasks.noTasks")}</p>
                ) : (
                  <ul className="task-list">
                    {entries.map((entry) => {
                      const status = taskViewStatus(entry, nowSecs);
                      return (
                        <li className="task-row" key={entry.code}>
                          <div className="task-row-main">
                            <div className="task-title-line">
                              {status === "claimed" || status === "ready" ? (
                                <CheckCircle2 size={13} aria-hidden="true" />
                              ) : (
                                <span className="task-dot" aria-hidden="true" />
                              )}
                              <span className="task-title">{entry.title || entry.code}</span>
                              <Chip tone={statusTone(status)}>{t(taskStatusKey(status))}</Chip>
                              {status === "manual" ||
                              status === "desktop" ||
                              status === "unknown" ? null : (
                                <Chip tone="neutral">
                                  {t(taskDispositionKey(entry.disposition))}
                                </Chip>
                              )}
                            </div>
                            {entry.description ? (
                              <p className="task-desc" title={entry.description}>
                                {entry.description}
                              </p>
                            ) : null}
                            <div className="task-meta">
                              <span className="task-reward">
                                {t("tasks.reward", { amount: entry.reward })}
                              </span>
                              <span>
                                {t("tasks.progress", {
                                  current: entry.progress,
                                  target: entry.target,
                                })}
                              </span>
                              <span>{taskDeadline(entry, lang, t)}</span>
                              {entry.claimedAt !== null ? (
                                <span>
                                  {t("tasks.claimedAt", {
                                    time: formatBeijingShort(entry.claimedAt, lang),
                                  })}
                                </span>
                              ) : null}
                              <code className="task-code">{entry.code}</code>
                            </div>
                          </div>
                        </li>
                      );
                    })}
                  </ul>
                )}
              </div>
            );
          })}
        </div>
      )}
    </section>
  );
}
