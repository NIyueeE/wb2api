import { AlertCircle, CheckCircle2, ChevronRight, Clock, RefreshCw } from "lucide-react";
import { useId } from "react";

import type { AccountSummary, TaskRecord } from "../api/types";
import { Button, Chip } from "../components/ui";
import { useI18n } from "../i18n";
import { cx } from "../lib/cx";
import { formatBeijingShort, formatBeijingTime } from "../lib/format";
import {
  splitTaskEntries,
  type TaskViewStatus,
  taskCounts,
  taskDispositionKey,
  taskHistoryCounts,
  taskStatusKey,
  taskViewStatus,
} from "../lib/tasks";

export interface AccountTasksProps {
  account: AccountSummary;
  pending: boolean;
  checking: boolean;
  /** Whether the gateway's welfare eligibility rule accepts this account. */
  welfareEligible: boolean;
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

function TaskRows({ entries, nowSecs }: { entries: TaskRecord[]; nowSecs: number }) {
  const { t, lang } = useI18n();
  return (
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
                {status === "manual" || status === "desktop" || status === "unknown" ? null : (
                  <Chip tone="neutral">{t(taskDispositionKey(entry.disposition))}</Chip>
                )}
              </div>
              {entry.description ? (
                <p className="task-desc" title={entry.description}>
                  {entry.description}
                </p>
              ) : null}
              <div className="task-meta">
                <span className="task-reward">{t("tasks.reward", { amount: entry.reward })}</span>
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
  );
}

export function AccountTasks({
  account,
  pending,
  checking,
  welfareEligible,
  onCheckTasks,
}: AccountTasksProps) {
  const { t, lang } = useI18n();
  const titleId = useId();
  const nowSecs = Math.floor(Date.now() / 1000);

  if (!account.personalWelfare) {
    return null;
  }

  if (!account.tasksEnabled) {
    return (
      <section className="detail-section account-tasks" aria-labelledby={titleId}>
        <header className="detail-section-head">
          <div className="title-line">
            <h3 id={titleId}>{t("tasks.title")}</h3>
          </div>
        </header>
        <p className="section-note">{t("tasks.disabled")}</p>
      </section>
    );
  }

  const entries = account.tasks.entries;
  const counts = taskCounts(entries, nowSecs);
  const historyCounts = taskHistoryCounts(entries, nowSecs);
  const { active, history } = splitTaskEntries(entries, nowSecs);
  const scan = account.tasks.scan;
  const scanText = (() => {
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
  })();

  return (
    <section className="detail-section account-tasks" aria-labelledby={titleId}>
      <header className="detail-section-head">
        <div className="account-tasks-heading">
          <div className="title-line">
            <h3 id={titleId}>{t("tasks.title")}</h3>
            <span className="count-badge">{counts.active}</span>
          </div>
          <span
            className={cx("task-scan-note", !scan.lastOk && scan.lastAt > 0 && "task-scan-failed")}
            title={scan.lastError ? `${t("tasks.lastError")}: ${scan.lastError}` : undefined}
          >
            {!scan.lastOk && scan.lastAt > 0 ? (
              <AlertCircle size={12} aria-hidden="true" />
            ) : (
              <Clock size={12} aria-hidden="true" />
            )}
            {scanText}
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
          disabled={pending || !welfareEligible}
          onClick={() => onCheckTasks(account)}
        >
          <RefreshCw size={12} className={checking ? "spin" : undefined} aria-hidden="true" />
          {checking ? t("tasks.checking") : t("tasks.check")}
        </Button>
      </header>

      <div className="task-counts">
        <span>{t("tasks.active", { count: counts.active })}</span>
        <span>{t("tasks.manual", { count: counts.manual })}</span>
      </div>

      {entries.length === 0 ? (
        <p className="task-empty">{t("tasks.noTasks")}</p>
      ) : (
        <>
          {active.length === 0 ? (
            <p className="task-empty">{t("tasks.noActive")}</p>
          ) : (
            <TaskRows entries={active} nowSecs={nowSecs} />
          )}
          {history.length > 0 ? (
            <details className="task-history">
              <summary>
                <ChevronRight size={12} className="task-history-chevron" aria-hidden="true" />
                <span>
                  {t("tasks.history", {
                    claimed: historyCounts.claimed,
                    expired: historyCounts.expired,
                    retired: historyCounts.retired,
                  })}
                </span>
              </summary>
              <div className="task-history-body">
                <TaskRows entries={history} nowSecs={nowSecs} />
              </div>
            </details>
          ) : null}
        </>
      )}
    </section>
  );
}
