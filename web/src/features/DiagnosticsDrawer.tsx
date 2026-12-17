import {
  AlertCircle,
  AlertTriangle,
  Pause,
  Play,
  Search,
  X,
} from "lucide-react";
import { useEffect, useMemo, useRef, useState } from "react";

import type {
  Config,
  QuotasResponse,
  Stats,
  ThrottlesResponse,
} from "../api/types";
import { Dialog } from "../components/Dialog";
import { Button, Chip, IconButton, Spinner } from "../components/ui";
import type { LogTail } from "../hooks/useLogTail";
import { useI18n } from "../i18n";
import { errorMessage } from "../lib/errors";
import {
  formatBeijingTime,
  formatUptime,
  poolModeLabel,
  shortUid,
} from "../lib/format";

type LevelFilter = "ALL" | "INFO" | "WARN" | "ERROR";

export interface DiagnosticsDrawerProps {
  open: boolean;
  onClose: () => void;
  logs: LogTail;
  stats: Stats | null;
  statsError: string | null;
  throttles: ThrottlesResponse | null;
  throttlesError: string | null;
  quotas: QuotasResponse | null;
  quotasError: string | null;
  config: Config | null;
  configError: string | null;
  onLiftThrottles: () => Promise<number>;
}

export function DiagnosticsDrawer({
  open,
  onClose,
  logs,
  stats,
  statsError,
  throttles,
  throttlesError,
  quotas,
  quotasError,
  config,
  configError,
  onLiftThrottles,
}: DiagnosticsDrawerProps) {
  const { t, lang } = useI18n();
  const [level, setLevel] = useState<LevelFilter>("ALL");
  const [query, setQuery] = useState("");
  const [liftConfirm, setLiftConfirm] = useState(false);
  const [lifting, setLifting] = useState(false);
  const [liftError, setLiftError] = useState<string | null>(null);
  const listRef = useRef<HTMLDivElement>(null);
  const followRef = useRef(true);

  useEffect(() => {
    if (!open) {
      setLiftConfirm(false);
      setLiftError(null);
      setLifting(false);
      return;
    }
    followRef.current = true;
  }, [open]);

  useEffect(() => {
    if (open) {
      setLiftConfirm(false);
      setLiftError(null);
    }
  }, [open, throttles?.count]);

  const filtered = useMemo(() => {
    const needle = query.trim().toLowerCase();
    return logs.lines.filter((line) => {
      if (level !== "ALL" && line.level.toUpperCase() !== level) {
        return false;
      }
      if (!needle) {
        return true;
      }
      return (
        line.message.toLowerCase().includes(needle) ||
        line.target.toLowerCase().includes(needle) ||
        line.level.toLowerCase().includes(needle)
      );
    });
  }, [logs.lines, level, query]);

  const lastSeq = filtered[filtered.length - 1]?.seq ?? 0;
  useEffect(() => {
    if (!open || !followRef.current) {
      return;
    }
    const node = listRef.current;
    if (node) {
      node.scrollTop = node.scrollHeight;
    }
  }, [open, lastSeq, logs.paused, level, query]);

  const lift = async () => {
    if (lifting) {
      return;
    }
    setLifting(true);
    setLiftError(null);
    try {
      await onLiftThrottles();
      setLiftConfirm(false);
    } catch (caught) {
      setLiftError(errorMessage(caught));
    } finally {
      setLifting(false);
    }
  };

  const statsRows = stats
    ? Object.entries(stats.routes).sort(([left], [right]) => left.localeCompare(right))
    : [];
  const throttleRows = throttles?.data ?? [];
  const quotaRows = quotas?.data ?? [];

  return (
    <Dialog
      open={open}
      onClose={onClose}
      dismissible
      labelledBy="diagnostics-title"
      placement="bottom"
      className="dialog-sheet"
    >
      <div className="diag-drawer">
        <header className="diag-head">
          <div className="title-line">
            <h2 id="diagnostics-title">{t("diag.title")}</h2>
            {logs.paused ? (
              <Chip tone="warn">{t("diag.paused")}</Chip>
            ) : (
              <span className="diag-live">
                <span className="live-dot" aria-hidden="true" />
                {t("diag.live")}
              </span>
            )}
          </div>
          <div className="diag-head-actions">
            <Button
              size="sm"
              variant="secondary"
              onClick={() => logs.setPaused(!logs.paused)}
            >
              {logs.paused ? (
                <Play size={12} aria-hidden="true" />
              ) : (
                <Pause size={12} aria-hidden="true" />
              )}
              {logs.paused ? t("diag.resume") : t("diag.pause")}
            </Button>
            <IconButton size="sm" label={t("common.close")} onClick={onClose}>
              <X size={14} aria-hidden="true" />
            </IconButton>
          </div>
        </header>

        <div className="diag-body">
          <section className="log-pane" aria-label={t("diag.logs")}>
            <div className="log-toolbar">
              <label className="search-field">
                <Search size={14} aria-hidden="true" />
                <input
                  value={query}
                  placeholder={t("diag.search")}
                  aria-label={t("diag.search")}
                  onChange={(event) => setQuery(event.target.value)}
                />
              </label>
              <label className="level-select">
                <span className="visually-hidden">{t("diag.level")}</span>
                <select
                  aria-label={t("diag.level")}
                  value={level}
                  onChange={(event) => setLevel(event.target.value as LevelFilter)}
                >
                  <option value="ALL">{t("diag.levels.all")}</option>
                  <option value="INFO">INFO</option>
                  <option value="WARN">WARN</option>
                  <option value="ERROR">ERROR</option>
                </select>
              </label>
            </div>

            {logs.error ? (
              <div className="inline-error" role="alert">
                <AlertCircle size={14} aria-hidden="true" />
                <div className="inline-error-body">
                  <span>{t("diag.logs")}</span>
                  <code>{logs.error}</code>
                </div>
              </div>
            ) : null}
            {logs.overflow ? <p className="section-note">{t("diag.overflow")}</p> : null}

            <div
              className="log-list"
              ref={listRef}
              onScroll={(event) => {
                const node = event.currentTarget;
                followRef.current =
                  node.scrollHeight - node.scrollTop - node.clientHeight < 28;
              }}
            >
              {logs.loading && logs.lines.length === 0 ? (
                <div className="log-empty">
                  <Spinner size={12} />
                  {t("common.loading")}
                </div>
              ) : filtered.length === 0 ? (
                <div className="log-empty">
                  {logs.lines.length === 0 ? t("diag.noLogs") : t("diag.noMatch")}
                </div>
              ) : (
                filtered.map((line) => {
                  const upper = line.level.toUpperCase();
                  return (
                    <div className="log-row" key={line.seq}>
                      <span className="log-row-time mono">{line.iso}</span>
                      <span
                        className={`log-row-level log-level${upper === "WARN" ? " is-warn" : ""}${
                          upper === "ERROR" || upper === "FATAL" ? " is-error" : ""
                        }`}
                      >
                        {line.level}
                      </span>
                      <span className="log-row-target">{line.target}</span>
                      <span className="log-row-message">{line.message}</span>
                    </div>
                  );
                })
              )}
            </div>
          </section>

          <aside className="diag-side">
            <section className="diag-section">
              <h3>{t("diag.stats")}</h3>
              {statsError && !stats ? (
                <p className="diag-error">{statsError}</p>
              ) : stats ? (
                <>
                  <div className="stat-grid">
                    <div className="stat-cell">
                      <span className="stat-label">{t("diag.uptime")}</span>
                      <strong>{formatUptime(stats.uptimeSecs, lang)}</strong>
                    </div>
                    <div className="stat-cell">
                      <span className="stat-label">{t("diag.requests")}</span>
                      <strong>{stats.requests}</strong>
                    </div>
                    <div className="stat-cell">
                      <span className="stat-label">{t("diag.failures")}</span>
                      <strong>{stats.failures}</strong>
                    </div>
                    <div className="stat-cell">
                      <span className="stat-label">{t("diag.inFlight")}</span>
                      <strong>{stats.inFlight}</strong>
                    </div>
                  </div>
                  {statsRows.length > 0 ? (
                    <div className="route-table">
                      <div className="route-row route-head">
                        <span>{t("diag.routes")}</span>
                        <span>{t("diag.requests")}</span>
                        <span>{t("diag.failures")}</span>
                        <span>ms</span>
                      </div>
                      {statsRows.map(([name, tally]) => (
                        <div className="route-row" key={name}>
                          <span className="mono">{name}</span>
                          <span>{tally.requests}</span>
                          <span>{tally.failures}</span>
                          <span>{tally.avgMs}</span>
                        </div>
                      ))}
                    </div>
                  ) : null}
                  <p className="section-note">{t("diag.pollNote")}</p>
                </>
              ) : (
                <div className="diag-loading">
                  <Spinner size={12} />
                  {t("common.loading")}
                </div>
              )}
            </section>

            <section className="diag-section">
              <div className="diag-section-head">
                <h3>{t("diag.throttles")}</h3>
                {throttleRows.length > 0 ? (
                  <Button
                    size="sm"
                    variant="secondary"
                    disabled={lifting}
                    onClick={() => {
                      setLiftConfirm(true);
                      setLiftError(null);
                    }}
                  >
                    {t("diag.liftAll")}
                  </Button>
                ) : null}
              </div>
              {throttlesError && !throttles ? (
                <p className="diag-error">{throttlesError}</p>
              ) : throttles === null ? (
                <div className="diag-loading">
                  <Spinner size={12} />
                  {t("common.loading")}
                </div>
              ) : throttleRows.length === 0 ? (
                <p className="section-note">{t("diag.noThrottles")}</p>
              ) : (
                <div className="throttle-list">
                  {throttleRows.map((row) => (
                    <div className="throttle-row" key={`${row.uid}-${row.model}`}>
                      <span className="mono">{shortUid(row.uid)}</span>
                      <span className="throttle-model">{row.model}</span>
                      <span className="muted">
                        {t("diag.throttleRemaining", { seconds: row.secondsLeft })}
                      </span>
                    </div>
                  ))}
                </div>
              )}
              {liftConfirm ? (
                <div className="lift-confirm">
                  <div className="lift-confirm-head">
                    <AlertTriangle size={13} aria-hidden="true" />
                    <strong>{t("diag.liftConfirmTitle")}</strong>
                  </div>
                  <p className="section-note">{t("diag.liftConfirmBody")}</p>
                  {liftError ? (
                    <div className="form-error" role="alert">
                      <AlertCircle size={14} aria-hidden="true" />
                      <span>{liftError}</span>
                    </div>
                  ) : null}
                  <div className="lift-actions">
                    <Button
                      size="sm"
                      variant="secondary"
                      disabled={lifting}
                      onClick={() => setLiftConfirm(false)}
                    >
                      {t("common.cancel")}
                    </Button>
                    <Button
                      size="sm"
                      variant="danger"
                      disabled={lifting}
                      onClick={() => void lift()}
                    >
                      {lifting ? t("common.saving") : t("diag.liftAll")}
                    </Button>
                  </div>
                </div>
              ) : null}
            </section>

            <section className="diag-section">
              <h3>{t("diag.quotas")}</h3>
              {quotasError && !quotas ? (
                <p className="diag-error">{quotasError}</p>
              ) : quotas === null ? (
                <div className="diag-loading">
                  <Spinner size={12} />
                  {t("common.loading")}
                </div>
              ) : quotaRows.length === 0 ? (
                <p className="section-note">{t("diag.noQuotas")}</p>
              ) : (
                <div className="quota-list">
                  {quotaRows.map((row) => {
                    const percent = Math.max(0, Math.min(100, row.percent));
                    return (
                      <div className="quota-row" key={`${row.uid}-${row.model}`}>
                        <div className="quota-head">
                          <span className="mono">{shortUid(row.uid)}</span>
                          <span className="throttle-model">{row.model}</span>
                          {row.full ? (
                            <Chip tone="danger">{t("diag.quotaFull")}</Chip>
                          ) : null}
                        </div>
                        <div className="quota-percent">
                          <span>{t("diag.quotaPercent", { percent: Math.round(percent) })}</span>
                          <span className="muted">
                            {row.resetAt > 0
                              ? t("diag.quotaReset", {
                                  time: formatBeijingTime(row.resetAt, lang),
                                })
                              : ""}
                          </span>
                        </div>
                        <div className="progress-track" aria-hidden="true">
                          <span className="progress-fill" style={{ width: `${percent}%` }} />
                        </div>
                      </div>
                    );
                  })}
                </div>
              )}
            </section>

            <section className="diag-section">
              <h3>{t("diag.deployment")}</h3>
              {configError && !config ? (
                <p className="diag-error">{configError}</p>
              ) : config === null ? (
                <div className="diag-loading">
                  <Spinner size={12} />
                  {t("common.loading")}
                </div>
              ) : (
                <dl className="deploy-list">
                  <div>
                    <dt>{t("diag.version")}</dt>
                    <dd className="mono">{config.version}</dd>
                  </div>
                  <div>
                    <dt>{t("diag.bind")}</dt>
                    <dd className="mono">{config.bind}</dd>
                  </div>
                  <div>
                    <dt>{t("diag.accountsDir")}</dt>
                    <dd className="mono">{config.accountsDir}</dd>
                  </div>
                  <div>
                    <dt>{t("diag.adminKeys")}</dt>
                    <dd>{config.adminKeys}</dd>
                  </div>
                  <div>
                    <dt>{t("diag.cors")}</dt>
                    <dd className="mono">
                      {config.corsOrigins.length > 0
                        ? config.corsOrigins.join(", ")
                        : t("diag.corsNone")}
                    </dd>
                  </div>
                  <div>
                    <dt>{t("diag.maxChat")}</dt>
                    <dd>
                      {config.maxConcurrentChat > 0
                        ? config.maxConcurrentChat
                        : t("diag.unlimited")}
                    </dd>
                  </div>
                  <div>
                    <dt>{t("settings.poolLabel")}</dt>
                    <dd>{poolModeLabel(config.poolMode, lang)}</dd>
                  </div>
                </dl>
              )}
            </section>
          </aside>
        </div>
      </div>
    </Dialog>
  );
}
