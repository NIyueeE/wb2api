import { useId } from "react";

import type { Stats } from "../api/types";
import { Spinner } from "../components/ui";
import { useI18n } from "../i18n";
import { formatNumber, formatUptime, shortUid } from "../lib/format";
import { accountUsage, chatTotals, tokenTotals, topModels, usageTail } from "../lib/stats";

/** The overview keeps the card compact; everything beyond is summed below it. */
const OVERVIEW_ROWS = 4;

export interface OverviewCardProps {
  stats: Stats | null;
  statsError: string | null;
  accountNames: Record<string, string>;
}

export function OverviewCard({ stats, statsError, accountNames }: OverviewCardProps) {
  const { t, lang } = useI18n();
  const titleId = useId();

  const chat = stats ? chatTotals(stats) : null;
  const tokens = stats ? tokenTotals(stats) : null;
  const allModels = stats ? topModels(stats, Number.MAX_SAFE_INTEGER) : [];
  const allAccounts = stats ? accountUsage(stats, Number.MAX_SAFE_INTEGER) : [];
  const models = allModels.slice(0, OVERVIEW_ROWS);
  const accounts = allAccounts.slice(0, OVERVIEW_ROWS);
  const modelTail = usageTail(allModels, OVERVIEW_ROWS);
  const accountTail = usageTail(allAccounts, OVERVIEW_ROWS);
  const maxTokens = models.reduce((max, row) => Math.max(max, row.totalTokens), 1);
  const maxCredits = accounts.reduce((max, row) => Math.max(max, row.creditsUsed ?? 0), 0);

  return (
    <section className="card overview-card" aria-labelledby={titleId}>
      <header className="card-head">
        <div className="overview-heading">
          <div className="title-line">
            <h2 id={titleId}>{t("overview.title")}</h2>
          </div>
          <p className="section-note">{t("overview.subtitle")}</p>
        </div>
      </header>

      {stats === null ? (
        statsError ? (
          <p className="section-note card-pad">{statsError}</p>
        ) : (
          <div className="card-pad loading-row">
            <Spinner />
            <span>{t("common.loading")}</span>
          </div>
        )
      ) : (
        <div className="overview-body">
          <div className="stat-grid">
            <div className="stat-cell" title={t("overview.chatHint")}>
              <span className="stat-label">{t("overview.chatRequests")}</span>
              <strong>{formatNumber(chat?.requests ?? 0, lang, 0)}</strong>
            </div>
            <div className="stat-cell" title={t("overview.chatHint")}>
              <span className="stat-label">{t("overview.chatFailures")}</span>
              <strong>{formatNumber(chat?.failures ?? 0, lang, 0)}</strong>
            </div>
            <div className="stat-cell">
              <span className="stat-label">{t("overview.promptTokens")}</span>
              <strong>{formatNumber(tokens?.promptTokens ?? 0, lang, 0)}</strong>
            </div>
            <div className="stat-cell">
              <span className="stat-label">{t("overview.completionTokens")}</span>
              <strong>{formatNumber(tokens?.completionTokens ?? 0, lang, 0)}</strong>
            </div>
            <div className="stat-cell" title={t("overview.inFlightHint")}>
              <span className="stat-label">{t("diag.inFlight")}</span>
              <strong>{formatNumber(stats.inFlight, lang, 0)}</strong>
            </div>
            <div className="stat-cell">
              <span className="stat-label">{t("diag.uptime")}</span>
              <strong>{formatUptime(stats.uptimeSecs, lang)}</strong>
            </div>
          </div>

          <div className="overview-models">
            <h3 title={t("overview.modelsHint")}>{t("overview.models")}</h3>
            {models.length === 0 ? (
              <p className="section-note">{t("overview.noModels")}</p>
            ) : (
              <div className="overview-model-list">
                {models.map((row) => (
                  <div className="overview-model" key={row.model}>
                    <div className="overview-model-head">
                      <span className="overview-model-name mono" title={row.model}>
                        {row.model}
                      </span>
                      <span className="overview-model-meta">
                        {t("overview.modelUsage", {
                          requests: formatNumber(row.requests, lang, 0),
                          tokens: formatNumber(row.totalTokens, lang, 0),
                        })}
                      </span>
                    </div>
                    <div className="progress-track" aria-hidden="true">
                      <span
                        className="progress-fill"
                        style={{
                          width: `${Math.max(3, Math.round((row.totalTokens / maxTokens) * 100))}%`,
                        }}
                      />
                    </div>
                  </div>
                ))}
              </div>
            )}
            {modelTail.count > 0 ? (
              <p className="section-note">
                {t("overview.moreModels", {
                  count: modelTail.count,
                  requests: formatNumber(modelTail.requests, lang, 0),
                  tokens: formatNumber(modelTail.totalTokens, lang, 0),
                })}
              </p>
            ) : null}
          </div>

          <div className="overview-models">
            <h3 title={t("overview.accountsHint")}>{t("overview.accounts")}</h3>
            {accounts.length === 0 ? (
              <p className="section-note">{t("overview.noAccounts")}</p>
            ) : (
              <div className="overview-model-list">
                {accounts.map((row) => {
                  const credits = row.creditsUsed;
                  const width =
                    credits !== null && credits > 0 && maxCredits > 0
                      ? Math.max(3, Math.round((credits / maxCredits) * 100))
                      : 0;
                  return (
                    <div className="overview-model" key={row.account}>
                      <div className="overview-model-head">
                        <span className="overview-model-name" title={row.account}>
                          {accountNames[row.account] ?? shortUid(row.account)}
                        </span>
                        <span className="overview-model-meta" title={t("overview.creditsHint")}>
                          {credits === null
                            ? t("overview.accountUsageNoCredit", {
                                requests: formatNumber(row.requests, lang, 0),
                              })
                            : t("overview.accountUsage", {
                                requests: formatNumber(row.requests, lang, 0),
                                credits: formatNumber(credits, lang),
                              })}
                        </span>
                      </div>
                      {width > 0 ? (
                        <div className="progress-track" aria-hidden="true">
                          <span className="progress-fill" style={{ width: `${width}%` }} />
                        </div>
                      ) : null}
                    </div>
                  );
                })}
              </div>
            )}
            {accountTail.count > 0 ? (
              <p className="section-note">
                {t("overview.moreAccounts", {
                  count: accountTail.count,
                  requests: formatNumber(accountTail.requests, lang, 0),
                })}
              </p>
            ) : null}
          </div>
        </div>
      )}
    </section>
  );
}
