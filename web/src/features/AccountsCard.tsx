import {
  AlertCircle,
  CheckCircle2,
  ChevronRight,
  Circle,
  Clock,
  GripVertical,
  LogIn,
  Play,
  Plus,
  RefreshCw,
  RotateCw,
  Trash2,
  Upload,
  X,
} from "lucide-react";
import {
  type DragEvent as ReactDragEvent,
  useEffect,
  useId,
  useMemo,
  useRef,
  useState,
} from "react";

import type {
  AccountSummary,
  CreditPackage,
  CreditsDetail,
  CreditsSummary,
  PendingLogin,
} from "../api/types";
import { CopyButton } from "../components/CopyButton";
import { ActionMenu, MenuItem } from "../components/Menu";
import { Button, Chip, IconButton, Switch } from "../components/ui";
import { useNow } from "../hooks/useNow";
import { type TranslationKey, useI18n } from "../i18n";
import {
  accountCanRunWelfare,
  accountDisplayName,
  accountNeedsRelogin,
  accountNeedsRenewalWarning,
  accountStateLabelKey,
  accountStateTone,
  classifyAccountState,
} from "../lib/accounts";
import { cx } from "../lib/cx";
import {
  beijingDayString,
  formatBeijingFull,
  formatBeijingShort,
  formatBeijingTime,
  formatNumber,
  shortUid,
} from "../lib/format";
import { moveAccountBySteps, moveAccountByUid, sortAccountsByPriority } from "../lib/priority";
import { quotaResetLabel, remainingSeconds } from "../lib/quota";
import { taskCounts } from "../lib/tasks";
import { nextWelfareRetry, ROUTINE_KEYS, routineStatuses, welfareDoneCount } from "../lib/welfare";
import { AccountTasks } from "./AccountTasks";

const CREDIT_STATE_KEYS: Record<string, TranslationKey> = {
  active: "credits.state.active",
  available: "credits.state.available",
  used_up: "credits.state.used_up",
  expired: "credits.state.expired",
};

function creditStateLabel(state: string, t: ReturnType<typeof useI18n>["t"]): string {
  const key = CREDIT_STATE_KEYS[state];
  return key ? t(key) : state || t("common.none");
}

function creditStateTone(state: string): "green" | "neutral" | "warn" | "danger" {
  if (state === "active" || state === "available") {
    return "green";
  }
  if (state === "expired") {
    return "danger";
  }
  return "neutral";
}

export interface AccountsCardProps {
  accounts: AccountSummary[];
  credits: CreditsSummary | null;
  creditDetails: Record<string, CreditsDetail | undefined>;
  creditDetailsLoading: Record<string, boolean | undefined>;
  creditDetailsError: Record<string, string | undefined>;
  onLoadCreditDetail: (uid: string, refresh?: boolean) => void;
  onRefreshCredits: () => void;
  creditsRefreshing: boolean;
  onRefreshTokens: () => void;
  tokensRefreshing: boolean;
  onOpenAddAccount: (tab: "device" | "import") => void;
  onToggleEnabled: (account: AccountSummary, enabled: boolean) => void;
  onToggleTasks: (account: AccountSummary, tasksEnabled: boolean) => void;
  onRefreshToken: (account: AccountSummary) => void;
  onRelogin: (account: AccountSummary) => void;
  onReorderPriorities: (ordered: AccountSummary[]) => void;
  priorityBusy?: boolean;
  onRunWelfare: (account: AccountSummary) => void;
  onRunWelfareAll: () => void;
  onDelete: (account: AccountSummary) => void;
  pendingUids?: ReadonlySet<string>;
  /** Accounts whose task check is currently running. */
  checkingUids: ReadonlySet<string>;
  onCheckTasks: (account: AccountSummary) => void;
  pendingLogins?: PendingLogin[];
  onResumePendingLogin?: (state: string) => void;
  onCancelPendingLogin?: (state: string) => void;
}

export function AccountsCard(props: AccountsCardProps) {
  const { t, lang } = useI18n();
  const accountsTitleId = useId();
  const priorityHintId = useId();
  const [expanded, setExpanded] = useState<string | null>(null);
  const [dragUid, setDragUid] = useState<string | null>(null);
  const [dropTarget, setDropTarget] = useState<{ uid: string; after: boolean } | null>(null);
  const [announcement, setAnnouncement] = useState("");
  const listRef = useRef<HTMLDivElement>(null);
  const dragUidRef = useRef<string | null>(null);
  const accounts = props.accounts;
  const hasAccounts = accounts.length > 0;
  const nowSecs = useNow(hasAccounts);
  const today = beijingDayString();
  const orderedAccounts = useMemo(() => sortAccountsByPriority(accounts), [accounts]);
  const orderedRef = useRef(orderedAccounts);
  orderedRef.current = orderedAccounts;
  const priorityDisabled = Boolean(props.priorityBusy);
  const priorityDisabledRef = useRef(priorityDisabled);
  priorityDisabledRef.current = priorityDisabled;
  const onReorderRef = useRef(props.onReorderPriorities);
  onReorderRef.current = props.onReorderPriorities;
  const creditsByUid = new Map((props.credits?.data ?? []).map((row) => [row.uid, row] as const));
  const total = props.credits?.balance ?? null;
  const updatedAt = props.credits?.updatedAt ?? null;
  const creditAccountCount = props.credits?.accounts ?? 0;
  const creditedAccounts = props.credits?.accountsWithCreditData ?? 0;
  const creditCoverage =
    total !== null && creditedAccounts < creditAccountCount
      ? { known: creditedAccounts, count: creditAccountCount }
      : null;
  const pending = props.pendingUids ?? new Set<string>();

  useEffect(() => {
    const list = listRef.current;
    if (!list || !hasAccounts) {
      return;
    }
    const rowFromTarget = (target: EventTarget | null): HTMLElement | null => {
      if (!(target instanceof Element)) {
        return null;
      }
      const row = target.closest<HTMLElement>(".account-row");
      return row && list.contains(row) ? row : null;
    };
    const isAfterMidpoint = (row: HTMLElement, clientY: number): boolean => {
      const line = row.querySelector<HTMLElement>(".account-line") ?? row;
      const rect = line.getBoundingClientRect();
      return clientY > rect.top + rect.height / 2;
    };
    const onDragOver = (event: DragEvent) => {
      const draggedUid = dragUidRef.current;
      if (!draggedUid || priorityDisabledRef.current) {
        return;
      }
      const row = rowFromTarget(event.target);
      const uid = row?.dataset.uid;
      if (!row || !uid || uid === draggedUid) {
        return;
      }
      event.preventDefault();
      if (event.dataTransfer) {
        event.dataTransfer.dropEffect = "move";
      }
      const after = isAfterMidpoint(row, event.clientY);
      setDropTarget((current) =>
        current?.uid === uid && current.after === after ? current : { uid, after },
      );
    };
    const onDrop = (event: DragEvent) => {
      const draggedUid = dragUidRef.current;
      if (!draggedUid || priorityDisabledRef.current) {
        return;
      }
      const row = rowFromTarget(event.target);
      const uid = row?.dataset.uid;
      if (!row || !uid || uid === draggedUid) {
        return;
      }
      event.preventDefault();
      const current = orderedRef.current;
      const next = moveAccountByUid(current, draggedUid, uid, isAfterMidpoint(row, event.clientY));
      dragUidRef.current = null;
      setDragUid(null);
      setDropTarget(null);
      if (!next || next.every((account, index) => account.uid === current[index]?.uid)) {
        return;
      }
      const moved = next.find((account) => account.uid === draggedUid);
      if (moved) {
        setAnnouncement(
          t("accounts.priorityMoved", {
            name: accountDisplayName(moved),
            position: next.indexOf(moved) + 1,
            count: next.length,
          }),
        );
      }
      onReorderRef.current(next);
    };
    list.addEventListener("dragover", onDragOver);
    list.addEventListener("drop", onDrop);
    return () => {
      list.removeEventListener("dragover", onDragOver);
      list.removeEventListener("drop", onDrop);
    };
  }, [hasAccounts, t]);

  const clearDrag = () => {
    dragUidRef.current = null;
    setDragUid(null);
    setDropTarget(null);
  };

  const beginDrag = (account: AccountSummary, event: ReactDragEvent<HTMLButtonElement>) => {
    if (priorityDisabled) {
      event.preventDefault();
      return;
    }
    dragUidRef.current = account.uid;
    setDragUid(account.uid);
    setDropTarget(null);
    event.dataTransfer.effectAllowed = "move";
    event.dataTransfer.setData("text/plain", account.uid);
    const row = event.currentTarget.closest<HTMLElement>(".account-row");
    const image = row?.querySelector<HTMLElement>(".account-line") ?? row;
    if (image) {
      event.dataTransfer.setDragImage(image, 18, 18);
    }
  };

  const moveBySteps = (account: AccountSummary, name: string, delta: number) => {
    if (priorityDisabled) {
      return;
    }
    const current = orderedAccounts;
    const next = moveAccountBySteps(current, account.uid, delta);
    if (!next || next.every((item, index) => item.uid === current[index]?.uid)) {
      return;
    }
    setAnnouncement(
      t("accounts.priorityMoved", {
        name,
        position: next.findIndex((item) => item.uid === account.uid) + 1,
        count: next.length,
      }),
    );
    props.onReorderPriorities(next);
  };

  const toggleExpanded = (uid: string) => {
    const next = expanded === uid ? null : uid;
    setExpanded(next);
    if (next) {
      props.onLoadCreditDetail(next);
    }
  };

  return (
    <section className="card accounts-card" aria-labelledby={accountsTitleId}>
      <header className="card-head accounts-head">
        <div className="accounts-heading">
          <div className="title-line">
            <h2 id={accountsTitleId}>{t("accounts.title")}</h2>
            <span className="count-badge">{accounts.length}</span>
          </div>
          <div className="accounts-total" title={t("accounts.total")}>
            <span className="muted">{t("accounts.total")}</span>
            <strong>
              {total === null ? t("accounts.unknownBalance") : formatNumber(total, lang)}
            </strong>
            {total !== null ? <span className="muted">{t("accounts.creditUnit")}</span> : null}
            {creditCoverage ? (
              <span className="accounts-updated">
                {t("accounts.creditCoverage", {
                  known: creditCoverage.known,
                  count: creditCoverage.count,
                })}
              </span>
            ) : null}
            {updatedAt ? (
              <span className="accounts-updated">
                {t("accounts.updatedAt", { time: formatBeijingShort(updatedAt, lang) })}
              </span>
            ) : null}
          </div>
        </div>
        {accounts.length > 0 ? (
          <div className="head-actions">
            <IconButton
              label={t("accounts.refreshCredits")}
              disabled={props.creditsRefreshing}
              onClick={props.onRefreshCredits}
            >
              <RefreshCw
                size={14}
                className={props.creditsRefreshing ? "spin" : undefined}
                aria-hidden="true"
              />
            </IconButton>
            <ActionMenu>
              <MenuItem
                icon={<RotateCw size={14} aria-hidden="true" />}
                disabled={props.tokensRefreshing}
                onSelect={props.onRefreshTokens}
              >
                {t("accounts.refreshTokens")}
              </MenuItem>
              <MenuItem
                icon={<Play size={14} aria-hidden="true" />}
                onSelect={props.onRunWelfareAll}
              >
                {t("welfareDialog.doAll")}
              </MenuItem>
            </ActionMenu>
            <Button size="sm" variant="secondary" onClick={() => props.onOpenAddAccount("import")}>
              <Upload size={13} aria-hidden="true" />
              {t("accounts.import")}
            </Button>
            <Button size="sm" variant="primary" onClick={() => props.onOpenAddAccount("device")}>
              <Plus size={14} aria-hidden="true" />
              {t("accounts.login")}
            </Button>
          </div>
        ) : null}
      </header>

      {props.pendingLogins && props.pendingLogins.length > 0 ? (
        <div className="pending-strip" role="status">
          <div className="pending-strip-head">
            <Clock size={13} aria-hidden="true" />
            <span>{t("addAccount.pendingTitle")}</span>
          </div>
          {props.pendingLogins.map((login) => (
            <div className="pending-row" key={login.state}>
              <span className="pending-age">
                {t("addAccount.pendingAge", { seconds: Math.floor(login.ageSecs) })}
              </span>
              <Button
                size="sm"
                variant="secondary"
                onClick={() => props.onResumePendingLogin?.(login.state)}
              >
                {t("addAccount.continue")}
              </Button>
              <IconButton
                size="sm"
                label={t("addAccount.cancelPending")}
                onClick={() => props.onCancelPendingLogin?.(login.state)}
              >
                <X size={12} aria-hidden="true" />
              </IconButton>
            </div>
          ))}
        </div>
      ) : null}

      {orderedAccounts.length > 1 ? (
        <p className="priority-hint" id={priorityHintId}>
          <GripVertical size={12} aria-hidden="true" />
          <span>{t("accounts.priorityHint")}</span>
        </p>
      ) : null}
      <span className="visually-hidden" role="status">
        {announcement}
      </span>

      {accounts.length === 0 ? (
        <div className="empty-state accounts-empty">
          <p className="empty-title">{t("accounts.emptyTitle")}</p>
          <p className="empty-body">{t("accounts.emptyBody")}</p>
          <div className="empty-actions">
            <Button variant="primary" onClick={() => props.onOpenAddAccount("device")}>
              <Plus size={14} aria-hidden="true" />
              {t("accounts.emptyLogin")}
            </Button>
            <Button variant="secondary" onClick={() => props.onOpenAddAccount("import")}>
              <Upload size={13} aria-hidden="true" />
              {t("accounts.emptyImport")}
            </Button>
          </div>
        </div>
      ) : (
        <div className="account-list" ref={listRef}>
          {orderedAccounts.map((account) => {
            const name = accountDisplayName(account);
            const kind = classifyAccountState(account);
            const reloginNeeded = accountNeedsRelogin(kind);
            const renewalWarning = accountNeedsRenewalWarning(account);
            // Manual welfare and task checks share the gateway's eligibility
            // rule, so no action invites a call the server will refuse.
            const welfareEligible = accountCanRunWelfare(account, nowSecs);
            const modelCooldowns = account.modelCooldowns ?? [];
            const modelQuotas = account.modelQuotas ?? [];
            const coolingSecondsLeft = remainingSeconds(
              account.cooldownUntil,
              account.cooldownSecondsLeft,
              nowSecs,
            );
            const coolingLabel =
              kind === "cooling" && coolingSecondsLeft > 0
                ? t("accounts.state.coolingFor", { seconds: coolingSecondsLeft })
                : t(accountStateLabelKey(kind));
            const modelCooldownTitle = modelCooldowns
              .map(
                (row) =>
                  `${row.model} · ${t("accounts.modelCoolingRemaining", {
                    seconds: remainingSeconds(row.expiresAt, row.secondsLeft, nowSecs),
                  })}`,
              )
              .join("\n");
            const modelQuotaTitle = modelQuotas
              .map((row) => `${row.model} · ${quotaResetLabel(row, nowSecs, lang, t)}`)
              .join("\n");
            const isExpanded = expanded === account.uid;
            const isPending = pending.has(account.uid);
            const handleDisabled = isPending || priorityDisabled;
            const isDragging = dragUid === account.uid;
            const isDropBefore =
              dropTarget?.uid === account.uid && !dropTarget.after && !isDragging;
            const isDropAfter = dropTarget?.uid === account.uid && dropTarget.after && !isDragging;
            const creditRow = creditsByUid.get(account.uid);
            const hasBalance = creditRow !== undefined && Number.isFinite(creditRow.remain);
            const progress = account.welfare;
            const dayMatches = Boolean(progress && progress.day === today);
            const done = welfareDoneCount(progress, today);
            const retry = nextWelfareRetry(progress, today);
            const taskChecking = props.checkingUids.has(account.uid);
            let taskSummary: string | null = null;
            let taskSummaryWarn = false;
            if (account.personalWelfare && account.tasksEnabled) {
              const counts = taskCounts(account.tasks.entries, nowSecs);
              if (account.tasks.scan.lastAt === 0) {
                taskSummary = t("tasks.summaryUnchecked");
              } else if (counts.active === 0) {
                taskSummary = t("tasks.summaryNone");
              } else if (counts.manual > 0) {
                taskSummary = t("tasks.summaryManual", {
                  active: counts.active,
                  manual: counts.manual,
                });
                taskSummaryWarn = true;
              } else {
                taskSummary = t("tasks.summaryActive", { active: counts.active });
              }
            }
            return (
              <div
                key={account.uid}
                data-uid={account.uid}
                className={cx(
                  "account-row",
                  isExpanded && "is-expanded",
                  isDragging && "is-dragging",
                  isDropBefore && "drop-before",
                  isDropAfter && "drop-after",
                )}
              >
                <div className="account-line">
                  {orderedAccounts.length > 1 ? (
                    <button
                      type="button"
                      className="drag-handle"
                      draggable={!handleDisabled}
                      aria-label={t("accounts.priorityMove", { name })}
                      aria-describedby={priorityHintId}
                      aria-disabled={handleDisabled || undefined}
                      title={t("accounts.priorityHint")}
                      onDragStart={(event) => beginDrag(account, event)}
                      onDragEnd={clearDrag}
                      onKeyDown={(event) => {
                        if (event.key !== "ArrowUp" && event.key !== "ArrowDown") {
                          return;
                        }
                        event.preventDefault();
                        if (handleDisabled) {
                          return;
                        }
                        moveBySteps(account, name, event.key === "ArrowUp" ? -1 : 1);
                      }}
                    >
                      <GripVertical size={15} aria-hidden="true" />
                    </button>
                  ) : null}
                  <button
                    type="button"
                    className="account-main"
                    aria-expanded={isExpanded}
                    aria-controls={`account-detail-${account.uid}`}
                    onClick={() => toggleExpanded(account.uid)}
                  >
                    <span className="account-info">
                      <span className="account-line-top">
                        <span
                          className={cx(
                            "status-dot",
                            account.ready ? "status-dot-green" : "status-dot-warn",
                          )}
                          aria-hidden="true"
                        />
                        <span className="account-names">
                          <span className="account-name">{name}</span>
                          <span className="account-uid mono" title={account.uid}>
                            {shortUid(account.uid)}
                          </span>
                        </span>
                        {kind !== "ready" ? (
                          <Chip
                            tone={accountStateTone(kind)}
                            className="account-state-chip"
                            icon={kind === "disabled" ? undefined : <AlertCircle size={11} />}
                          >
                            <span title={account.state}>{coolingLabel}</span>
                          </Chip>
                        ) : null}
                      </span>
                      <span className="account-welfare">
                        {modelCooldowns.length > 0 ? (
                          <Chip tone="warn" icon={<Clock size={11} aria-hidden="true" />}>
                            <span title={modelCooldownTitle}>
                              {t("accounts.modelCooling", { count: modelCooldowns.length })}
                            </span>
                          </Chip>
                        ) : null}
                        {modelQuotas.length > 0 ? (
                          <Chip tone="danger" icon={<AlertCircle size={11} aria-hidden="true" />}>
                            <span title={modelQuotaTitle}>
                              {t("accounts.modelQuota", { count: modelQuotas.length })}
                            </span>
                          </Chip>
                        ) : null}
                        {dayMatches ? (
                          <>
                            <span className="welfare-count">
                              {t("accounts.welfareToday", { done })}
                            </span>
                            {retry ? (
                              <span
                                className={cx(
                                  "welfare-retry",
                                  retry.attempt.nextAt <= nowSecs && "is-due",
                                )}
                                title={t("welfare.failures", {
                                  count: retry.attempt.failures,
                                })}
                              >
                                <Clock size={11} aria-hidden="true" />
                                {retry.attempt.nextAt > nowSecs
                                  ? t("accounts.welfareRetry", {
                                      time: formatBeijingTime(retry.attempt.nextAt, lang),
                                    })
                                  : t("welfare.dueNow")}
                              </span>
                            ) : null}
                          </>
                        ) : (
                          <span className="welfare-not-started">
                            {t("accounts.welfareNotStarted")}
                          </span>
                        )}
                        {taskSummary ? (
                          <span
                            className={cx("account-task-summary", taskSummaryWarn && "is-warn")}
                          >
                            {taskSummary}
                          </span>
                        ) : null}
                      </span>
                    </span>
                    <ChevronRight
                      size={14}
                      className={cx("account-chevron", isExpanded && "is-open")}
                      aria-hidden="true"
                    />
                  </button>

                  <div className="account-side">
                    <span
                      className={cx("account-credit", !hasBalance && "is-unknown")}
                      title={hasBalance ? undefined : t("accounts.creditUnknown")}
                    >
                      {hasBalance ? (
                        <>
                          <span className="account-credit-number">
                            {formatNumber(creditRow.remain, lang)}
                          </span>
                          <span className="account-credit-unit">{t("accounts.creditUnit")}</span>
                        </>
                      ) : (
                        "—"
                      )}
                    </span>
                    <span className="switch-field">
                      <span>{t("accounts.enable")}</span>
                      <Switch
                        checked={account.enabled}
                        disabled={isPending}
                        label={`${t("accounts.enable")} · ${name}`}
                        onChange={(next) => props.onToggleEnabled(account, next)}
                      />
                    </span>
                    <span className="switch-field">
                      <span>{t("accounts.tasks")}</span>
                      <Switch
                        checked={account.tasksEnabled}
                        disabled={isPending}
                        label={`${t("accounts.tasks")} · ${name}`}
                        onChange={(next) => props.onToggleTasks(account, next)}
                      />
                    </span>
                    {reloginNeeded ? (
                      <Button
                        size="sm"
                        variant="primary"
                        disabled={isPending}
                        onClick={() => props.onRelogin(account)}
                      >
                        <LogIn size={13} aria-hidden="true" />
                        {t("accounts.relogin")}
                      </Button>
                    ) : null}
                    <IconButton
                      size="sm"
                      label={`${t("accounts.refreshToken")} · ${name}`}
                      disabled={isPending}
                      onClick={() => props.onRefreshToken(account)}
                    >
                      <RefreshCw
                        size={13}
                        className={isPending ? "spin" : undefined}
                        aria-hidden="true"
                      />
                    </IconButton>
                    <ActionMenu label={`${t("common.more")} · ${name}`}>
                      <MenuItem
                        icon={<LogIn size={14} aria-hidden="true" />}
                        disabled={isPending}
                        onSelect={() => props.onRelogin(account)}
                      >
                        {t("accounts.relogin")}
                      </MenuItem>
                      <MenuItem
                        icon={<Play size={14} aria-hidden="true" />}
                        disabled={isPending || !welfareEligible}
                        onSelect={() => props.onRunWelfare(account)}
                      >
                        {t("accounts.runWelfare")}
                      </MenuItem>
                      <MenuItem
                        danger
                        icon={<Trash2 size={14} aria-hidden="true" />}
                        disabled={isPending}
                        onSelect={() => props.onDelete(account)}
                      >
                        {t("accounts.delete")}
                      </MenuItem>
                    </ActionMenu>
                  </div>
                </div>

                {isExpanded ? (
                  <div className="account-detail" id={`account-detail-${account.uid}`}>
                    <div className="fact-grid">
                      <div className="fact fact-wide">
                        <span className="fact-label">{t("accounts.uid")}</span>
                        <span className="fact-value fact-inline">
                          <span className="mono uid-full">{account.uid}</span>
                          <CopyButton value={account.uid} label={t("accounts.uidCopy")} />
                        </span>
                      </div>
                      <div className="fact">
                        <span className="fact-label">{t("accounts.realm")}</span>
                        <span className="fact-value">
                          {account.realm === "cn" ? t("accounts.realmCn") : account.realm}
                        </span>
                      </div>
                      <div className="fact">
                        <span className="fact-label">{t("accounts.product")}</span>
                        <span className="fact-value">{account.product || "—"}</span>
                      </div>
                      <div className="fact">
                        <span className="fact-label">{t("accounts.source")}</span>
                        <span className="fact-value">{account.source || "—"}</span>
                      </div>
                      <div className="fact">
                        <span className="fact-label">{t("accounts.expiresAt")}</span>
                        <span className="fact-value">
                          {formatBeijingFull(account.expiresAt, lang)}
                        </span>
                      </div>
                      <div className="fact">
                        <span className="fact-label">{t("accounts.lastCheckin")}</span>
                        <span className="fact-value">{account.lastCheckin || "—"}</span>
                      </div>
                      <div className="fact">
                        <span className="fact-label">{t("accounts.lastActivity")}</span>
                        <span className="fact-value">{account.lastActivityReport || "—"}</span>
                      </div>
                    </div>

                    {reloginNeeded ? (
                      <div className="detail-error" role="note">
                        <AlertCircle size={14} aria-hidden="true" />
                        <div>
                          <span className="detail-error-label">{t("accounts.reloginNeeded")}</span>
                          <span>{t("accounts.reloginHint")}</span>
                        </div>
                        <Button
                          size="sm"
                          variant="primary"
                          disabled={isPending}
                          onClick={() => props.onRelogin(account)}
                        >
                          {t("accounts.relogin")}
                        </Button>
                      </div>
                    ) : null}

                    {renewalWarning ? (
                      <div className="detail-error" role="note">
                        <AlertCircle size={14} aria-hidden="true" />
                        <div>
                          <span className="detail-error-label">
                            {t("accounts.noRefreshTokenTitle")}
                          </span>
                          <span>{t("accounts.noRefreshToken")}</span>
                        </div>
                      </div>
                    ) : null}

                    {account.lastError ? (
                      <div className="detail-error" role="note">
                        <AlertCircle size={14} aria-hidden="true" />
                        <div>
                          <span className="detail-error-label">{t("accounts.lastError")}</span>
                          <code>{account.lastError}</code>
                        </div>
                      </div>
                    ) : null}

                    {modelCooldowns.length > 0 ? (
                      <section className="detail-section">
                        <header className="detail-section-head">
                          <h3>{t("accounts.modelCoolingTitle")}</h3>
                        </header>
                        <div className="routine-grid">
                          {modelCooldowns.map((row) => (
                            <div className="routine-chip routine-warn" key={row.model}>
                              <Clock size={13} aria-hidden="true" />
                              <span className="routine-label" title={row.model}>
                                {row.model}
                              </span>
                              <span className="routine-detail">
                                {t("accounts.modelCoolingRemaining", {
                                  seconds: remainingSeconds(
                                    row.expiresAt,
                                    row.secondsLeft,
                                    nowSecs,
                                  ),
                                })}
                              </span>
                            </div>
                          ))}
                        </div>
                      </section>
                    ) : null}

                    {modelQuotas.length > 0 ? (
                      <section className="detail-section">
                        <header className="detail-section-head">
                          <h3>{t("accounts.modelQuotaTitle")}</h3>
                        </header>
                        <div className="routine-grid">
                          {modelQuotas.map((row) => (
                            <div className="routine-chip routine-warn" key={row.model}>
                              <AlertCircle size={13} aria-hidden="true" />
                              <span className="routine-label" title={row.model}>
                                {row.model}
                              </span>
                              <span className="routine-detail">
                                {quotaResetLabel(row, nowSecs, lang, t)}
                              </span>
                            </div>
                          ))}
                        </div>
                      </section>
                    ) : null}

                    <section className="detail-section">
                      <header className="detail-section-head">
                        <h3>{t("accounts.welfareToday", { done })}</h3>
                        <div className="detail-section-actions">
                          <Button
                            size="sm"
                            variant="ghost"
                            disabled={isPending || !welfareEligible}
                            onClick={() => props.onRunWelfare(account)}
                          >
                            <Play size={12} aria-hidden="true" />
                            {t("accounts.runWelfare")}
                          </Button>
                        </div>
                      </header>
                      <div className="routine-grid">
                        {routineStatuses(progress, today, nowSecs).map((routine) => {
                          const label = t(ROUTINE_KEYS[routine.name]);
                          const tone =
                            routine.status === "done"
                              ? "green"
                              : routine.status === "retry"
                                ? "warn"
                                : "neutral";
                          const detail =
                            routine.status === "done"
                              ? t("welfare.done")
                              : routine.status === "retry" && routine.attempt
                                ? routine.attempt.nextAt > nowSecs
                                  ? t("welfare.retry", {
                                      time: formatBeijingTime(routine.attempt.nextAt, lang),
                                    })
                                  : t("welfare.dueNow")
                                : t("welfare.notRun");
                          return (
                            <div
                              key={routine.name}
                              className={cx("routine-chip", `routine-${tone}`)}
                              title={
                                routine.attempt
                                  ? t("welfare.failures", {
                                      count: routine.attempt.failures,
                                    })
                                  : undefined
                              }
                            >
                              {routine.status === "done" ? (
                                <CheckCircle2 size={13} aria-hidden="true" />
                              ) : routine.status === "retry" ? (
                                <Clock size={13} aria-hidden="true" />
                              ) : (
                                <Circle size={12} aria-hidden="true" />
                              )}
                              <span className="routine-label">{label}</span>
                              <span className="routine-detail">{detail}</span>
                            </div>
                          );
                        })}
                      </div>
                      {!dayMatches ? (
                        <p className="section-note">{t("accounts.welfareNotStarted")}</p>
                      ) : null}
                    </section>

                    <AccountTasks
                      account={account}
                      pending={isPending}
                      checking={taskChecking}
                      welfareEligible={welfareEligible}
                      onCheckTasks={props.onCheckTasks}
                    />

                    <CreditDetailSection
                      uid={account.uid}
                      detail={props.creditDetails[account.uid]}
                      loading={Boolean(props.creditDetailsLoading[account.uid])}
                      error={props.creditDetailsError[account.uid]}
                      onLoad={props.onLoadCreditDetail}
                    />
                  </div>
                ) : null}
              </div>
            );
          })}
        </div>
      )}
    </section>
  );
}

function CreditDetailSection({
  uid,
  detail,
  loading,
  error,
  onLoad,
}: {
  uid: string;
  detail: CreditsDetail | undefined;
  loading: boolean;
  error: string | undefined;
  onLoad: (uid: string, refresh?: boolean) => void;
}) {
  const { t, lang } = useI18n();
  const credits = detail?.ok ? detail.credits : undefined;
  const packages = credits?.packages ?? [];
  const failure = error ?? (detail && !detail.ok ? detail.error : undefined);

  return (
    <section className="detail-section credit-detail">
      <header className="detail-section-head">
        <h3>{t("accounts.creditsTitle")}</h3>
        <div className="detail-section-actions">
          <Button size="sm" variant="ghost" disabled={loading} onClick={() => onLoad(uid, true)}>
            <RefreshCw size={12} className={loading ? "spin" : undefined} aria-hidden="true" />
            {t("accounts.creditRefresh")}
          </Button>
        </div>
      </header>

      {loading && !credits ? (
        <p className="section-note">{t("accounts.creditLoading")}</p>
      ) : failure ? (
        <div className="inline-error" role="alert">
          <AlertCircle size={14} aria-hidden="true" />
          <div className="inline-error-body">
            <span>{t("accounts.creditFailed")}</span>
            <code>{failure}</code>
          </div>
          <Button size="sm" variant="secondary" onClick={() => onLoad(uid)}>
            {t("common.retry")}
          </Button>
        </div>
      ) : credits ? (
        <>
          <div className="credit-overview">
            <span>
              {t("accounts.creditTotal")} <strong>{formatNumber(credits.size, lang)}</strong>
            </span>
            <span>
              {t("accounts.creditUsed")} <strong>{formatNumber(credits.used, lang)}</strong>
            </span>
            <span>
              {t("accounts.creditEarliest")}{" "}
              <strong>
                {credits.earliestExpiring?.expireTime ||
                  credits.earliestExpiring?.cycleEndTime ||
                  t("accounts.noExpiry")}
              </strong>
            </span>
          </div>
          {packages.length === 0 ? (
            <p className="section-note">{t("accounts.creditEmpty")}</p>
          ) : (
            <div className="package-list">
              {packages.map((pkg) => (
                <PackageRow
                  key={`${pkg.packageCode}-${pkg.resourceId}-${pkg.createTime}-${pkg.expireTime}`}
                  pkg={pkg}
                />
              ))}
            </div>
          )}
        </>
      ) : detail?.neverRefreshed ? (
        <p className="section-note">{t("accounts.creditNeverRefreshed")}</p>
      ) : (
        <p className="section-note">{t("accounts.creditEmpty")}</p>
      )}
    </section>
  );
}

function PackageRow({ pkg }: { pkg: CreditPackage }) {
  const { t, lang } = useI18n();
  const percent = pkg.size > 0 ? Math.max(0, Math.min(100, (pkg.remain / pkg.size) * 100)) : 0;
  const stateTone = creditStateTone(pkg.state);
  const expiry = pkg.expireTime || (pkg.daysLeft === null ? t("accounts.noExpiry") : "");
  return (
    <div className="package-row">
      <div className="package-head">
        <div className="package-title">
          <span className="package-name">{pkg.name || pkg.packageCode || "—"}</span>
          <Chip tone={stateTone}>{creditStateLabel(pkg.state, t)}</Chip>
        </div>
        <span className="package-amount">
          <strong>{formatNumber(pkg.remain, lang)}</strong>
          <span className="muted"> / {formatNumber(pkg.size, lang)}</span>
        </span>
      </div>
      <div className="progress-track" aria-hidden="true">
        <span className="progress-fill" style={{ width: `${percent}%` }} />
      </div>
      <div className="package-meta">
        <span>
          {t("accounts.creditUsed")} {formatNumber(pkg.used, lang)}
        </span>
        {expiry ? <span>{t("accounts.creditExpire", { time: expiry })}</span> : null}
      </div>
    </div>
  );
}
