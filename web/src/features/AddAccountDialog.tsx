import { AlertCircle, AlertTriangle, ExternalLink, FileJson, Upload, X } from "lucide-react";
import { type ChangeEvent, type FormEvent, useEffect, useId, useRef, useState } from "react";

import { ApiError, api } from "../api/client";
import type { LoginPollResponse, LoginStarted, PendingLogin } from "../api/types";
import { CopyButton } from "../components/CopyButton";
import { Dialog } from "../components/Dialog";
import { useToast } from "../components/Toast";
import { Button, IconButton, Segmented, Spinner } from "../components/ui";
import { useI18n } from "../i18n";
import { errorMessage, isTransientPollError } from "../lib/errors";

type AddTab = "device" | "import";

export interface AddAccountDialogProps {
  open: boolean;
  initialTab: AddTab;
  /** A pending login to resume when the card's pending strip is clicked. */
  resumeState: string | null;
  /** When set, the dialog reconnects this account instead of adding a new one. */
  targetAccount?: { uid: string; name: string } | null;
  onClose: () => void;
  /** Called after a login completes/cancels or an import succeeds. */
  onChanged: () => void;
}

const MAX_IMPORT_BYTES = 2 * 1024 * 1024;
const POLL_INTERVAL_MS = 1500;
const POLL_RETRY_MAX_MS = 10_000;

function safeAuthUrl(value: string): boolean {
  const trimmed = value.trim();
  const lower = trimmed.toLowerCase();
  return lower.startsWith("https://") || lower.startsWith("http://");
}

export function AddAccountDialog({
  open,
  initialTab,
  resumeState,
  targetAccount = null,
  onClose,
  onChanged,
}: AddAccountDialogProps) {
  const { t } = useI18n();
  const toast = useToast();
  const titleId = useId();
  const targetUid = targetAccount?.uid ?? null;
  const targetName = targetAccount?.name ?? "";
  const relogin = targetUid !== null;

  const [tab, setTab] = useState<AddTab>(initialTab);
  const [pending, setPending] = useState<PendingLogin[]>([]);
  const [login, setLogin] = useState<LoginStarted | null>(null);
  const [status, setStatus] = useState<LoginPollResponse | null>(null);
  const [starting, setStarting] = useState(false);
  const [cancelling, setCancelling] = useState(false);
  const [deviceError, setDeviceError] = useState<string | null>(null);
  const [pollWarning, setPollWarning] = useState<string | null>(null);

  const [importText, setImportText] = useState("");
  const [fileName, setFileName] = useState<string | null>(null);
  const [importError, setImportError] = useState<string | null>(null);
  const [importing, setImporting] = useState(false);

  const onCloseRef = useRef(onClose);
  const onChangedRef = useRef(onChanged);
  useEffect(() => {
    onCloseRef.current = onClose;
    onChangedRef.current = onChanged;
  }, [onClose, onChanged]);

  useEffect(() => {
    if (!open) {
      return;
    }
    setTab(relogin ? "device" : initialTab);
    setLogin(null);
    setStatus(null);
    setPending([]);
    setStarting(false);
    setCancelling(false);
    setDeviceError(null);
    setPollWarning(null);
    setImportText("");
    setFileName(null);
    setImportError(null);
    setImporting(false);

    let cancelled = false;
    void (async () => {
      try {
        const result = await api.pendingLogins();
        if (cancelled) {
          return;
        }
        const entries = relogin
          ? result.data.filter((entry) => entry.uid === targetUid)
          : result.data;
        setPending(entries);
        if (resumeState) {
          const target = entries.find((entry) => entry.state === resumeState);
          if (target) {
            setLogin({
              state: target.state,
              authUrl: target.authUrl,
              realm: target.realm,
              platform: target.platform,
            });
            setStatus({ status: "pending" });
          }
        }
      } catch {
        // Pending-login recovery is best-effort; starting a new login still works.
      }
    })();
    return () => {
      cancelled = true;
    };
  }, [open, initialTab, resumeState, relogin, targetUid]);

  useEffect(() => {
    if (!open || tab !== "device" || !login || status?.status !== "pending") {
      return;
    }
    let cancelled = false;
    let timer: number | null = null;
    let retryDelay = POLL_INTERVAL_MS;

    const poll = async () => {
      try {
        const result = await api.loginStatus(login.state);
        if (cancelled) {
          return;
        }
        retryDelay = POLL_INTERVAL_MS;
        setPollWarning(null);
        if (result.status === "pending") {
          timer = window.setTimeout(() => void poll(), POLL_INTERVAL_MS);
          return;
        }
        setStatus(result);
        if (result.status === "completed") {
          toast.push(
            "success",
            relogin
              ? t("addAccount.reloginSuccess", { name: targetName })
              : t("addAccount.completed"),
          );
          onChangedRef.current();
          onCloseRef.current();
        }
      } catch (caught) {
        if (cancelled) {
          return;
        }
        // A transport/5xx blip must not strand a login that is still pending
        // upstream: keep polling with a short backoff and say so in the panel.
        if (isTransientPollError(caught)) {
          setPollWarning(errorMessage(caught));
          retryDelay = Math.min(retryDelay * 2, POLL_RETRY_MAX_MS);
          timer = window.setTimeout(() => void poll(), retryDelay);
          return;
        }
        setPollWarning(null);
        setDeviceError(errorMessage(caught));
        setStatus(null);
      }
    };

    timer = window.setTimeout(() => void poll(), 900);
    return () => {
      cancelled = true;
      if (timer !== null) {
        window.clearTimeout(timer);
      }
    };
  }, [open, tab, login, status?.status, toast, t, relogin, targetName]);

  const refreshPending = async () => {
    try {
      const result = await api.pendingLogins();
      setPending(result.data);
    } catch {
      // Keep the previous list when the refresh fails.
    }
  };

  const startLogin = async () => {
    if (starting) {
      return;
    }
    setStarting(true);
    setDeviceError(null);
    setPollWarning(null);
    setStatus(null);
    try {
      const started = await api.startLogin(targetUid ?? undefined);
      setLogin(started);
      setStatus({ status: "pending" });
      void refreshPending();
    } catch (caught) {
      setDeviceError(errorMessage(caught));
    } finally {
      setStarting(false);
    }
  };

  const cancelLogin = async () => {
    if (cancelling) {
      return;
    }
    setCancelling(true);
    setDeviceError(null);
    setPollWarning(null);
    try {
      if (login) {
        try {
          await api.cancelLogin(login.state);
        } catch {
          // The login may already be gone; local state resets regardless.
        }
      }
      setLogin(null);
      setStatus(null);
      onChanged();
      void refreshPending();
    } finally {
      setCancelling(false);
    }
  };

  const resume = (entry: PendingLogin) => {
    setDeviceError(null);
    setPollWarning(null);
    setLogin({
      state: entry.state,
      authUrl: entry.authUrl,
      realm: entry.realm,
      platform: entry.platform,
    });
    setStatus({ status: "pending" });
  };

  const close = () => {
    if (starting || importing || cancelling) {
      return;
    }
    onClose();
  };

  const onPickFile = async (event: ChangeEvent<HTMLInputElement>) => {
    const file = event.target.files?.[0];
    event.target.value = "";
    if (!file) {
      return;
    }
    setImportError(null);
    if (file.size > MAX_IMPORT_BYTES) {
      setImportError(t("addAccount.importFileTooBig"));
      return;
    }
    try {
      const text = await file.text();
      setImportText(text);
      setFileName(file.name);
    } catch (caught) {
      setImportError(errorMessage(caught));
    }
  };

  const submitImport = async (event: FormEvent) => {
    event.preventDefault();
    if (importing) {
      return;
    }
    setImportError(null);
    let parsed: unknown;
    try {
      parsed = JSON.parse(importText);
    } catch {
      setImportError(t("addAccount.importInvalid"));
      return;
    }
    if (typeof parsed !== "object" || parsed === null || Array.isArray(parsed)) {
      setImportError(t("addAccount.importInvalid"));
      return;
    }
    setImporting(true);
    try {
      await api.importAccount(parsed);
      toast.push("success", t("addAccount.importDone"));
      setImportText("");
      setFileName(null);
      onChanged();
      onClose();
    } catch (caught) {
      if (caught instanceof ApiError && caught.status === 0) {
        setImportError(t("errors.network"));
      } else if (caught instanceof ApiError && caught.retryAfterSecs) {
        setImportError(t("errors.tooMany", { seconds: caught.retryAfterSecs }));
      } else {
        setImportError(errorMessage(caught));
      }
    } finally {
      setImporting(false);
    }
  };

  const statusText = (() => {
    if (deviceError) {
      return deviceError;
    }
    if (!status) {
      return null;
    }
    if (status.status === "expired") {
      return t("addAccount.expired");
    }
    if (status.status === "failed") {
      return status.mismatch
        ? t("addAccount.reloginMismatch")
        : t("addAccount.failed", { reason: status.reason ?? "" });
    }
    return null;
  })();

  return (
    <Dialog
      open={open}
      onClose={close}
      dismissible={!starting && !importing && !cancelling}
      labelledBy={titleId}
      className="dialog-wide"
    >
      <div className="dialog-body">
        <div className="dialog-head">
          <h2 id={titleId}>
            {relogin ? t("addAccount.reloginTitle", { name: targetName }) : t("addAccount.title")}
          </h2>
          <IconButton size="sm" label={t("common.close")} onClick={close}>
            <X size={14} aria-hidden="true" />
          </IconButton>
        </div>

        {relogin ? null : (
          <div className="add-tabs">
            <Segmented<AddTab>
              label={t("addAccount.title")}
              value={tab}
              disabled={starting || importing || cancelling || Boolean(login)}
              onChange={(next) => {
                setTab(next);
                setDeviceError(null);
              }}
              options={[
                { value: "device", label: t("addAccount.deviceTab") },
                { value: "import", label: t("addAccount.importTab") },
              ]}
            />
          </div>
        )}

        {relogin || tab === "device" ? (
          <div className="device-pane">
            <p className="dialog-note">
              {relogin
                ? t("addAccount.reloginHint", { name: targetName })
                : t("addAccount.deviceHint")}
            </p>

            {login ? (
              <div className="login-panel">
                <div className="secret-row">
                  <code className="inline-code mono login-url">{login.authUrl}</code>
                  <CopyButton value={login.authUrl} label={t("addAccount.copyUrl")} showLabel />
                </div>
                <div className="login-actions">
                  {safeAuthUrl(login.authUrl) ? (
                    <a
                      className="btn btn-secondary btn-sm"
                      href={login.authUrl}
                      target="_blank"
                      rel="noopener noreferrer"
                    >
                      <ExternalLink size={13} aria-hidden="true" />
                      {t("addAccount.openUrl")}
                    </a>
                  ) : null}
                  {status?.status === "pending" ? (
                    <span className="login-status">
                      <Spinner size={12} />
                      {t("addAccount.waiting")}
                      <span className="muted"> · {t("addAccount.pollNote")}</span>
                    </span>
                  ) : null}
                </div>
                {statusText ? (
                  <div className="form-error" role="alert">
                    <AlertCircle size={14} aria-hidden="true" />
                    <span>{statusText}</span>
                  </div>
                ) : null}
                {pollWarning && status?.status === "pending" ? (
                  <div className="notice notice-warn" role="status">
                    <AlertTriangle size={14} aria-hidden="true" />
                    <span>
                      {t("addAccount.pollRetrying")}
                      <span className="muted"> ({pollWarning})</span>
                    </span>
                  </div>
                ) : null}
                <div className="dialog-actions">
                  <Button
                    variant="secondary"
                    disabled={cancelling || starting}
                    onClick={() => void cancelLogin()}
                  >
                    {t("addAccount.cancel")}
                  </Button>
                  {status?.status === "expired" || status?.status === "failed" || deviceError ? (
                    <Button variant="primary" disabled={starting} onClick={() => void startLogin()}>
                      {starting ? t("addAccount.starting") : t("addAccount.restart")}
                    </Button>
                  ) : null}
                </div>
              </div>
            ) : (
              <>
                {pending.length > 0 ? (
                  <div className="pending-dialog-list">
                    <div className="pending-strip-head">
                      <span>{t("addAccount.pendingTitle")}</span>
                    </div>
                    {pending.map((entry) => (
                      <div className="pending-row" key={entry.state}>
                        <span className="pending-age">
                          {t("addAccount.pendingAge", {
                            seconds: Math.floor(entry.ageSecs),
                          })}
                        </span>
                        <Button size="sm" variant="secondary" onClick={() => resume(entry)}>
                          {t("addAccount.continue")}
                        </Button>
                      </div>
                    ))}
                  </div>
                ) : null}
                {deviceError ? (
                  <div className="form-error" role="alert">
                    <AlertCircle size={14} aria-hidden="true" />
                    <span>{deviceError}</span>
                  </div>
                ) : null}
                <div className="dialog-actions">
                  <Button variant="secondary" onClick={close}>
                    {t("common.cancel")}
                  </Button>
                  <Button variant="primary" disabled={starting} onClick={() => void startLogin()}>
                    {starting ? t("addAccount.starting") : t("addAccount.start")}
                  </Button>
                </div>
              </>
            )}
          </div>
        ) : (
          <form className="import-pane" onSubmit={(event) => void submitImport(event)}>
            <p className="dialog-note">{t("addAccount.importHint")}</p>
            <textarea
              className="input textarea mono"
              rows={6}
              value={importText}
              spellCheck={false}
              placeholder={t("addAccount.importPlaceholder")}
              onChange={(event) => setImportText(event.target.value)}
            />
            <div className="import-file-row">
              <label className="btn btn-secondary btn-sm file-pick">
                <FileJson size={13} aria-hidden="true" />
                {fileName
                  ? t("addAccount.chooseFileLabel", { name: fileName })
                  : t("addAccount.chooseFile")}
                <input
                  type="file"
                  accept=".json,application/json"
                  className="visually-hidden"
                  onChange={(event) => void onPickFile(event)}
                />
              </label>
            </div>
            <p className="section-note">{t("addAccount.importPrivacy")}</p>
            {importError ? (
              <div className="form-error" role="alert">
                <AlertCircle size={14} aria-hidden="true" />
                <span>{importError}</span>
              </div>
            ) : null}
            <div className="dialog-actions">
              <Button variant="secondary" disabled={importing} onClick={close}>
                {t("common.cancel")}
              </Button>
              <Button type="submit" variant="primary" disabled={importing || !importText.trim()}>
                <Upload size={13} aria-hidden="true" />
                {importing ? t("addAccount.importing") : t("addAccount.importSubmit")}
              </Button>
            </div>
          </form>
        )}
      </div>
    </Dialog>
  );
}
