import { AlertCircle, X } from "lucide-react";
import { useCallback, useEffect, useId, useMemo, useRef, useState } from "react";

import { api } from "../api/client";
import type { AccountSummary, CreditsDetail, PasswordChangeResponse } from "../api/types";
import { Dialog } from "../components/Dialog";
import { useToast } from "../components/Toast";
import { Button, IconButton, Spinner } from "../components/ui";
import { AddAccountDialog } from "../features/AddAccountDialog";
import { DiagnosticsDrawer } from "../features/DiagnosticsDrawer";
import { PasswordChangeForm } from "../features/PasswordChangeForm";
import { WelfareDialog, type WelfareTarget } from "../features/WelfareDialog";
import { useApiResource } from "../hooks/useApiResource";
import { useLogTail } from "../hooks/useLogTail";
import { useI18n } from "../i18n";
import { accountCanRunWelfare, accountDisplayName } from "../lib/accounts";
import { errorMessage } from "../lib/errors";
import { prioritiesForOrder } from "../lib/priority";
import { Console } from "./Console";
import { TopBar } from "./TopBar";

export interface ConsoleScreenProps {
  onSignOut: () => void;
  onPasswordChanged: (response: PasswordChangeResponse) => void;
}

export function ConsoleScreen({ onSignOut, onPasswordChanged }: ConsoleScreenProps) {
  const { t } = useI18n();
  const toast = useToast();
  const deleteTitleId = useId();
  const passwordTitleId = useId();

  const accountsRes = useApiResource((signal) => api.accounts(signal), 5000);
  const creditsRes = useApiResource((signal) => api.credits(signal), 5000);
  // Settings and API keys change only through this panel's own mutations,
  // which refresh them; polling them added requests and re-renders.
  const settingsRes = useApiResource((signal) => api.settings(signal), 0);
  const keysRes = useApiResource((signal) => api.apiKeys(signal), 0);
  const configRes = useApiResource((signal) => api.config(signal), 0);
  const statsRes = useApiResource((signal) => api.stats(signal), 5000);
  const throttlesRes = useApiResource((signal) => api.throttles(signal), 5000);
  const poolRes = useApiResource((signal) => api.pool(signal), 5000);
  const pendingRes = useApiResource((signal) => api.pendingLogins(signal), 5000);

  const [diagnosticsOpen, setDiagnosticsOpen] = useState(false);
  const quotasRes = useApiResource((signal) => api.quotas(signal), 5000, diagnosticsOpen);
  const logs = useLogTail(true, diagnosticsOpen ? 2000 : 4000);

  const [pendingUids, setPendingUids] = useState<ReadonlySet<string>>(new Set());
  const [taskCheckingUids, setTaskCheckingUids] = useState<ReadonlySet<string>>(new Set());
  const [creditsRefreshing, setCreditsRefreshing] = useState(false);
  const [tokensRefreshing, setTokensRefreshing] = useState(false);
  const [holdClearing, setHoldClearing] = useState(false);
  const [creditDetails, setCreditDetails] = useState<Record<string, CreditsDetail>>({});
  const [creditDetailsLoading, setCreditDetailsLoading] = useState<
    Record<string, boolean | undefined>
  >({});
  const [creditDetailsError, setCreditDetailsError] = useState<Record<string, string | undefined>>(
    {},
  );
  const [addOpen, setAddOpen] = useState(false);
  const [addTab, setAddTab] = useState<"device" | "import">("device");
  const [resumeState, setResumeState] = useState<string | null>(null);
  const [reloginTarget, setReloginTarget] = useState<{ uid: string; name: string } | null>(null);
  const [deleteTarget, setDeleteTarget] = useState<AccountSummary | null>(null);
  const [deleting, setDeleting] = useState(false);
  const [deleteError, setDeleteError] = useState<string | null>(null);
  const [welfareTarget, setWelfareTarget] = useState<WelfareTarget | null>(null);
  const [passwordOpen, setPasswordOpen] = useState(false);
  const [priorityOverrides, setPriorityOverrides] = useState<Record<string, number>>({});
  const [prioritySaving, setPrioritySaving] = useState(false);

  const refreshAccounts = accountsRes.refresh;
  const refreshCredits = creditsRes.refresh;
  const refreshSettings = settingsRes.refresh;
  const refreshKeys = keysRes.refresh;
  const refreshConfig = configRes.refresh;
  const refreshStats = statsRes.refresh;
  const refreshThrottles = throttlesRes.refresh;
  const refreshPool = poolRes.refresh;
  const refreshPending = pendingRes.refresh;
  const refreshQuotas = quotasRes.refresh;
  const refreshLogs = logs.refresh;

  const onAccountDataChanged = useCallback(() => {
    refreshAccounts();
    refreshCredits();
    refreshPending();
  }, [refreshAccounts, refreshCredits, refreshPending]);

  const closeAddDialog = useCallback(() => {
    setAddOpen(false);
    setResumeState(null);
    setReloginTarget(null);
    refreshPending();
  }, [refreshPending]);

  const handleLoadModels = useCallback(async () => {
    const [modelsConfig, models] = await Promise.all([api.modelsConfig(), api.models()]);
    return { config: modelsConfig, models };
  }, []);

  const handleSaveModels = useCallback(
    async (models: string[] | null) => {
      if (models === null) {
        await api.showAllModels();
      } else {
        await api.saveModels(models);
      }
      refreshSettings();
    },
    [refreshSettings],
  );

  const retryCore = () => {
    refreshAccounts();
    refreshCredits();
    refreshSettings();
    refreshKeys();
    refreshConfig();
    refreshStats();
    refreshThrottles();
    refreshPool();
    refreshPending();
    refreshQuotas();
    refreshLogs();
  };

  const accountsDataRef = useRef<AccountSummary[] | undefined>(undefined);
  const priorityRefreshSnapshotRef = useRef<AccountSummary[] | null>(null);
  const rawAccounts = accountsRes.data?.data;
  accountsDataRef.current = rawAccounts;
  const accounts = useMemo(() => {
    const list = rawAccounts ?? [];
    if (Object.keys(priorityOverrides).length === 0) {
      return list;
    }
    return list.map((account) => {
      const priority = priorityOverrides[account.uid];
      return priority === undefined || priority === account.priority
        ? account
        : { ...account, priority };
    });
  }, [rawAccounts, priorityOverrides]);

  useEffect(() => {
    if (!prioritySaving || priorityRefreshSnapshotRef.current === null) {
      return;
    }
    if (rawAccounts !== priorityRefreshSnapshotRef.current) {
      priorityRefreshSnapshotRef.current = null;
      setPriorityOverrides({});
      setPrioritySaving(false);
    }
  }, [rawAccounts, prioritySaving]);

  const accountNames = useMemo(() => {
    const map: Record<string, string> = {};
    for (const account of accounts) {
      map[account.uid] = accountDisplayName(account);
    }
    return map;
  }, [accounts]);

  const coreReady =
    accountsRes.data !== null &&
    creditsRes.data !== null &&
    settingsRes.data !== null &&
    keysRes.data !== null &&
    poolRes.data !== null;
  const coreLoading =
    accountsRes.loading ||
    creditsRes.loading ||
    settingsRes.loading ||
    keysRes.loading ||
    poolRes.loading;
  const coreError =
    accountsRes.error ?? creditsRes.error ?? settingsRes.error ?? keysRes.error ?? poolRes.error;
  const settings = settingsRes.data;
  const keys = keysRes.data;
  const config = configRes.data;
  const stats = statsRes.data;
  const throttles = throttlesRes.data;
  const pool = poolRes.data;
  const quotas = quotasRes.data;
  const pendingLogins = pendingRes.data?.data ?? [];
  const latestLog = logs.lines[logs.lines.length - 1] ?? null;
  const stale =
    [
      accountsRes,
      creditsRes,
      settingsRes,
      keysRes,
      statsRes,
      throttlesRes,
      poolRes,
      pendingRes,
      // Quotas poll only while the drawer is open; an old error must not keep
      // the stale bar up forever after it closes.
      ...(diagnosticsOpen ? [quotasRes] : []),
    ].some((resource) => resource.data !== null && resource.error !== null) ||
    configRes.error !== null ||
    (!logs.paused && logs.error !== null);

  if (!coreReady) {
    return (
      <div className="app-shell">
        <TopBar
          version={config?.version ?? null}
          apiOpen={keys?.open ?? null}
          onChangePassword={() => undefined}
          onSignOut={onSignOut}
        />
        <main className="console-gate">
          {coreError && !coreLoading ? (
            <div className="card console-gate-card" role="alert">
              <AlertCircle size={18} aria-hidden="true" />
              <h2>{t("errors.requestFailed")}</h2>
              <code>{coreError}</code>
              <Button variant="primary" onClick={retryCore}>
                {t("common.retry")}
              </Button>
            </div>
          ) : (
            <div className="console-gate-loading">
              <Spinner size={16} />
              <span>{t("common.loading")}</span>
            </div>
          )}
        </main>
      </div>
    );
  }

  const setAccountPending = (uid: string, pending: boolean) => {
    setPendingUids((current) => {
      const next = new Set(current);
      if (pending) {
        next.add(uid);
      } else {
        next.delete(uid);
      }
      return next;
    });
  };

  const setTaskChecking = (uid: string, checking: boolean) => {
    setTaskCheckingUids((current) => {
      const next = new Set(current);
      if (checking) {
        next.add(uid);
      } else {
        next.delete(uid);
      }
      return next;
    });
  };

  const actionError = (error: unknown) => {
    const detail = errorMessage(error);
    toast.push("error", `${t("errors.requestFailed")}: ${detail}`);
  };

  const handleToggleEnabled = async (account: AccountSummary, enabled: boolean) => {
    if (pendingUids.has(account.uid)) {
      return;
    }
    setAccountPending(account.uid, true);
    try {
      await api.patchAccount(account.uid, { enabled });
      refreshAccounts();
    } catch (error) {
      actionError(error);
    } finally {
      setAccountPending(account.uid, false);
    }
  };

  const handleToggleTasks = async (account: AccountSummary, tasksEnabled: boolean) => {
    if (pendingUids.has(account.uid)) {
      return;
    }
    setAccountPending(account.uid, true);
    try {
      await api.patchAccount(account.uid, { tasksEnabled });
      refreshAccounts();
    } catch (error) {
      actionError(error);
    } finally {
      setAccountPending(account.uid, false);
    }
  };

  const handleRefreshToken = async (account: AccountSummary) => {
    if (pendingUids.has(account.uid)) {
      return;
    }
    setAccountPending(account.uid, true);
    try {
      const result = await api.refreshAccount(account.uid);
      if (!result.ok) {
        toast.push(
          "error",
          t("accounts.refreshFailed", {
            error: result.error ?? t("errors.requestFailed"),
          }),
        );
      }
      refreshAccounts();
    } catch (error) {
      actionError(error);
    } finally {
      setAccountPending(account.uid, false);
    }
  };

  const handleCheckTasks = async (account: AccountSummary) => {
    if (pendingUids.has(account.uid)) {
      return;
    }
    setAccountPending(account.uid, true);
    setTaskChecking(account.uid, true);
    try {
      const response = await api.welfare({
        uid: account.uid,
        routine: "growth",
        claim: true,
      });
      const outcome = response.data[0];
      if (outcome?.ok) {
        toast.push("success", t("tasks.checked", { amount: outcome.earnedCredit ?? 0 }));
      } else {
        toast.push("error", t("tasks.checkFailed"));
      }
      onAccountDataChanged();
    } catch (error) {
      actionError(error);
    } finally {
      setTaskChecking(account.uid, false);
      setAccountPending(account.uid, false);
    }
  };

  const handleReorderPriorities = async (ordered: AccountSummary[]) => {
    if (prioritySaving || ordered.length < 2) {
      return;
    }
    const targets = prioritiesForOrder(ordered.length);
    const changes: Array<{ uid: string; priority: number }> = [];
    const overrides: Record<string, number> = {};
    ordered.forEach((account, index) => {
      const priority = targets[index] ?? 0;
      if (account.priority !== priority) {
        changes.push({ uid: account.uid, priority });
        overrides[account.uid] = priority;
      }
    });
    if (changes.length === 0) {
      return;
    }
    setPrioritySaving(true);
    setPriorityOverrides(overrides);
    try {
      for (const change of changes) {
        await api.patchAccount(change.uid, { priority: change.priority });
      }
      priorityRefreshSnapshotRef.current = accountsDataRef.current ?? [];
      refreshAccounts();
    } catch (error) {
      priorityRefreshSnapshotRef.current = null;
      setPriorityOverrides({});
      setPrioritySaving(false);
      actionError(error);
      refreshAccounts();
    }
  };

  const handleRefreshCredits = async () => {
    if (creditsRefreshing) {
      return;
    }
    setCreditsRefreshing(true);
    try {
      const result = await api.refreshCredits();
      if (result.busy) {
        toast.push("info", t("accounts.creditsBusy"));
      }
      refreshCredits();
      refreshAccounts();
    } catch (error) {
      actionError(error);
    } finally {
      setCreditsRefreshing(false);
    }
  };

  const handleRefreshTokens = async () => {
    if (tokensRefreshing) {
      return;
    }
    setTokensRefreshing(true);
    try {
      const result = await api.refreshAccounts();
      const failed = result.data.filter((entry) => !entry.ok).length;
      if (failed > 0) {
        toast.push(
          "error",
          t("accounts.refreshSomeFailed", {
            failed,
            total: result.data.length,
          }),
        );
      }
      refreshAccounts();
      refreshCredits();
    } catch (error) {
      actionError(error);
    } finally {
      setTokensRefreshing(false);
    }
  };

  const loadCreditDetail = async (uid: string, refresh = false) => {
    if (creditDetailsLoading[uid]) {
      return;
    }
    setCreditDetailsLoading((current) => ({ ...current, [uid]: true }));
    setCreditDetailsError((current) => ({ ...current, [uid]: undefined }));
    try {
      const detail = await api.creditDetail(uid, refresh);
      setCreditDetails((current) => ({ ...current, [uid]: detail }));
      if (!detail.ok) {
        setCreditDetailsError((current) => ({
          ...current,
          [uid]: detail.error ?? t("errors.requestFailed"),
        }));
      }
    } catch (error) {
      setCreditDetailsError((current) => ({ ...current, [uid]: errorMessage(error) }));
    } finally {
      setCreditDetailsLoading((current) => ({ ...current, [uid]: false }));
    }
  };

  const confirmDelete = async () => {
    if (!deleteTarget || deleting) {
      return;
    }
    setDeleting(true);
    setDeleteError(null);
    try {
      await api.deleteAccount(deleteTarget.uid);
      toast.push("success", t("accountDelete.done"));
      setDeleteTarget(null);
      onAccountDataChanged();
    } catch (error) {
      setDeleteError(errorMessage(error));
    } finally {
      setDeleting(false);
    }
  };

  const openWelfareForAccount = (account: AccountSummary) => {
    setWelfareTarget({
      uid: account.uid,
      name: accountDisplayName(account),
      eligibleCount: 0,
    });
  };

  const openWelfareForAll = () => {
    const eligible = accounts.filter((account) => accountCanRunWelfare(account)).length;
    setWelfareTarget({ uid: null, name: "", eligibleCount: eligible });
  };

  const openRelogin = (account: AccountSummary) => {
    setReloginTarget({ uid: account.uid, name: accountDisplayName(account) });
    setAddTab("device");
    setResumeState(null);
    setAddOpen(true);
  };

  const openDiagnostics = () => {
    logs.setPaused(false);
    setDiagnosticsOpen(true);
  };

  const closeDiagnostics = () => {
    logs.setPaused(false);
    setDiagnosticsOpen(false);
  };

  const liftThrottles = async (): Promise<number> => {
    const result = await api.clearThrottles();
    toast.push("success", t("diag.lifted", { count: result.lifted }));
    refreshThrottles();
    refreshAccounts();
    refreshStats();
    return result.lifted;
  };

  const clearRestrictionHold = async () => {
    if (holdClearing) {
      return;
    }
    setHoldClearing(true);
    try {
      const result = await api.patchPool({ clearRestrictionHold: true });
      if (result.restrictionHoldCleared) {
        toast.push("success", t("settings.holdCleared"));
      }
      refreshPool();
      refreshAccounts();
    } catch (error) {
      actionError(error);
    } finally {
      setHoldClearing(false);
    }
  };

  const cancelPendingLogin = async (state: string) => {
    try {
      await api.cancelLogin(state);
    } catch (error) {
      actionError(error);
    } finally {
      refreshPending();
    }
  };

  const handleCreateKey = async (name: string) => {
    const created = await api.createApiKey(name);
    refreshKeys();
    return created;
  };

  const handleRevokeKey = async (id: string) => {
    await api.revokeApiKey(id);
    refreshKeys();
  };

  const handlePatchSettings = async (patch: {
    poolMode?: "auto" | "manual";
    welfareEnabled?: boolean;
  }) => {
    await api.patchSettings(patch);
    refreshSettings();
    refreshConfig();
  };

  return (
    <>
      <Console
        version={config?.version ?? null}
        apiOpen={keys?.open ?? null}
        accounts={{
          accounts,
          credits: creditsRes.data,
          creditDetails,
          creditDetailsLoading,
          creditDetailsError,
          onLoadCreditDetail: (uid, refresh) => void loadCreditDetail(uid, refresh),
          onRefreshCredits: () => void handleRefreshCredits(),
          creditsRefreshing,
          onRefreshTokens: () => void handleRefreshTokens(),
          tokensRefreshing,
          onOpenAddAccount: (tab) => {
            setReloginTarget(null);
            setAddTab(tab);
            setResumeState(null);
            setAddOpen(true);
          },
          onToggleEnabled: (account, enabled) => void handleToggleEnabled(account, enabled),
          onToggleTasks: (account, tasksEnabled) => void handleToggleTasks(account, tasksEnabled),
          onRefreshToken: (account) => void handleRefreshToken(account),
          onRelogin: (account) => openRelogin(account),
          onReorderPriorities: (ordered) => void handleReorderPriorities(ordered),
          priorityBusy: prioritySaving,
          onRunWelfare: openWelfareForAccount,
          onRunWelfareAll: openWelfareForAll,
          onDelete: (account) => {
            setDeleteError(null);
            setDeleteTarget(account);
          },
          pendingUids,
          checkingUids: taskCheckingUids,
          onCheckTasks: (account) => void handleCheckTasks(account),
          pendingLogins,
          onResumePendingLogin: (state) => {
            const entry = pendingLogins.find((login) => login.state === state);
            setReloginTarget(
              entry?.uid ? { uid: entry.uid, name: accountNames[entry.uid] ?? entry.uid } : null,
            );
            setAddTab("device");
            setResumeState(state);
            setAddOpen(true);
          },
          onCancelPendingLogin: (state) => void cancelPendingLogin(state),
        }}
        keys={{
          keys: keys ?? null,
          onCreateKey: handleCreateKey,
          onRevokeKey: handleRevokeKey,
        }}
        settings={{
          settings: settings ?? null,
          onPatchSettings: handlePatchSettings,
          onLoadModels: handleLoadModels,
          onSaveModels: handleSaveModels,
        }}
        stats={stats}
        statsError={statsRes.error}
        throttleCount={throttles?.count ?? 0}
        restrictionHoldSecs={pool?.restrictionHoldSecs ?? null}
        clearingRestrictionHold={holdClearing}
        onClearRestrictionHold={() => void clearRestrictionHold()}
        latestLog={latestLog}
        onChangePassword={() => setPasswordOpen(true)}
        onSignOut={onSignOut}
        onOpenDiagnostics={openDiagnostics}
        stale={stale}
        onRetryStale={retryCore}
      />

      <AddAccountDialog
        open={addOpen}
        initialTab={addTab}
        resumeState={resumeState}
        targetAccount={reloginTarget}
        onClose={closeAddDialog}
        onChanged={onAccountDataChanged}
      />

      <WelfareDialog
        open={welfareTarget !== null}
        target={welfareTarget}
        accountNames={accountNames}
        onClose={() => setWelfareTarget(null)}
        onFinished={onAccountDataChanged}
        onOpenLogs={() => {
          setWelfareTarget(null);
          openDiagnostics();
        }}
      />

      <Dialog
        open={deleteTarget !== null}
        onClose={() => {
          if (!deleting) {
            setDeleteTarget(null);
            setDeleteError(null);
          }
        }}
        dismissible={!deleting}
        labelledBy={deleteTitleId}
        className="dialog-narrow"
      >
        <div className="dialog-body">
          <div className="dialog-head">
            <h2 id={deleteTitleId}>{t("accountDelete.title")}</h2>
            <IconButton
              size="sm"
              label={t("common.close")}
              disabled={deleting}
              onClick={() => {
                setDeleteTarget(null);
                setDeleteError(null);
              }}
            >
              <X size={14} aria-hidden="true" />
            </IconButton>
          </div>
          <p className="dialog-note">
            {t("accountDelete.body", {
              name: deleteTarget ? accountDisplayName(deleteTarget) : "",
            })}
          </p>
          {deleteError ? (
            <div className="form-error" role="alert">
              <AlertCircle size={14} aria-hidden="true" />
              <span>{deleteError}</span>
            </div>
          ) : null}
          <div className="dialog-actions">
            <Button
              variant="secondary"
              disabled={deleting}
              onClick={() => {
                setDeleteTarget(null);
                setDeleteError(null);
              }}
            >
              {t("common.cancel")}
            </Button>
            <Button variant="danger" disabled={deleting} onClick={() => void confirmDelete()}>
              {deleting ? t("common.saving") : t("accountDelete.confirm")}
            </Button>
          </div>
        </div>
      </Dialog>

      <Dialog
        open={passwordOpen}
        onClose={() => setPasswordOpen(false)}
        labelledBy={passwordTitleId}
        className="dialog-narrow"
      >
        <div className="dialog-body">
          <div className="dialog-head">
            <h2 id={passwordTitleId}>{t("password.changeTitle")}</h2>
            <IconButton size="sm" label={t("common.close")} onClick={() => setPasswordOpen(false)}>
              <X size={14} aria-hidden="true" />
            </IconButton>
          </div>
          <PasswordChangeForm
            submitLabel={t("password.submit")}
            onDone={(response) => {
              setPasswordOpen(false);
              onPasswordChanged(response);
            }}
          />
        </div>
      </Dialog>

      <DiagnosticsDrawer
        open={diagnosticsOpen}
        onClose={closeDiagnostics}
        logs={logs}
        stats={stats}
        statsError={statsRes.error}
        throttles={throttles}
        throttlesError={throttlesRes.error}
        quotas={quotas}
        quotasError={quotasRes.error}
        config={config}
        configError={configRes.error}
        onLiftThrottles={liftThrottles}
      />
    </>
  );
}
