import { AlertCircle, Check, Play, X } from "lucide-react";
import { type FormEvent, useEffect, useId, useState } from "react";

import { ApiError, api } from "../api/client";
import type { RoutineName, WelfareResponse } from "../api/types";
import { Dialog } from "../components/Dialog";
import { Button, Chip, IconButton, Spinner, Switch } from "../components/ui";
import { useI18n } from "../i18n";
import { errorMessage } from "../lib/errors";
import { shortUid } from "../lib/format";
import { ROUTINE_KEYS, ROUTINES } from "../lib/welfare";

export interface WelfareTarget {
  uid: string | null;
  name: string;
  eligibleCount: number;
}

export interface WelfareDialogProps {
  open: boolean;
  target: WelfareTarget | null;
  accountNames: Record<string, string>;
  onClose: () => void;
  onFinished: () => void;
  onOpenLogs: () => void;
}

export function WelfareDialog({
  open,
  target,
  accountNames,
  onClose,
  onFinished,
  onOpenLogs,
}: WelfareDialogProps) {
  const { t } = useI18n();
  const titleId = useId();
  const [selected, setSelected] = useState<Set<RoutineName>>(new Set(ROUTINES));
  const [claim, setClaim] = useState(true);
  const [pending, setPending] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [response, setResponse] = useState<WelfareResponse | null>(null);

  useEffect(() => {
    if (!open) {
      return;
    }
    setSelected(new Set(ROUTINES));
    setClaim(true);
    setPending(false);
    setError(null);
    setResponse(null);
  }, [open]);

  const noTargets = target !== null && target.uid === null && target.eligibleCount === 0;

  const toggle = (routine: RoutineName) => {
    setError(null);
    setSelected((current) => {
      const next = new Set(current);
      if (next.has(routine)) {
        next.delete(routine);
      } else {
        next.add(routine);
      }
      return next;
    });
  };

  const submit = async (event: FormEvent) => {
    event.preventDefault();
    if (!target || pending || noTargets) {
      return;
    }
    if (selected.size === 0) {
      setError(t("welfareDialog.selectAtLeastOne"));
      return;
    }
    setPending(true);
    setError(null);
    setResponse(null);
    try {
      const routines = ROUTINES.filter((routine) => selected.has(routine));
      const body: { uid?: string; claim: boolean; routine?: string } = { claim };
      if (target.uid !== null) {
        body.uid = target.uid;
      }
      // The dialog only runs the five daily routines. Sending the explicit
      // list keeps the API's full-cycle default (which also includes growth)
      // out of this path; activity tasks have their own check button.
      body.routine = routines.join(",");
      const result = await api.welfare(body);
      setResponse(result);
      onFinished();
    } catch (caught) {
      if (caught instanceof ApiError) {
        if (caught.status === 429) {
          setError(t("welfareDialog.hold", { seconds: caught.retryAfterSecs ?? 30 }));
        } else if (caught.status === 0) {
          setError(t("errors.network"));
        } else {
          setError(caught.detail || t("errors.requestFailed"));
        }
      } else {
        setError(errorMessage(caught));
      }
    } finally {
      setPending(false);
    }
  };

  const close = () => {
    if (!pending) {
      onClose();
    }
  };

  const title = target?.uid === null ? t("welfareDialog.doAllTitle") : t("welfareDialog.title");
  const outcomeRows = response?.data ?? [];

  return (
    <Dialog
      open={open}
      onClose={close}
      dismissible={!pending}
      labelledBy={titleId}
      className="dialog-wide"
    >
      <form className="dialog-body" onSubmit={(event) => void submit(event)}>
        <div className="dialog-head">
          <div>
            <h2 id={titleId}>{title}</h2>
            <p className="dialog-note">
              {target
                ? target.uid === null
                  ? t("welfareDialog.targetAll", { count: target.eligibleCount })
                  : t("welfareDialog.targetSingle", { name: target.name })
                : ""}
            </p>
          </div>
          <IconButton size="sm" label={t("common.close")} disabled={pending} onClick={close}>
            <X size={14} aria-hidden="true" />
          </IconButton>
        </div>

        <p className="dialog-note">{t("welfareDialog.subtitle")}</p>

        {noTargets ? (
          <div className="notice notice-warn" role="status">
            <AlertCircle size={14} aria-hidden="true" />
            <span>{t("welfareDialog.noTargets")}</span>
          </div>
        ) : (
          <>
            <div className="field">
              <span className="field-label">{t("welfareDialog.routines")}</span>
              <div className="routine-checks">
                {ROUTINES.map((routine) => (
                  <label className="check-row" key={routine}>
                    <input
                      type="checkbox"
                      checked={selected.has(routine)}
                      disabled={pending}
                      onChange={() => toggle(routine)}
                    />
                    <span className="check-box" aria-hidden="true">
                      {selected.has(routine) ? <Check size={12} /> : null}
                    </span>
                    <span>{t(ROUTINE_KEYS[routine])}</span>
                  </label>
                ))}
              </div>
            </div>

            <div className="claim-row">
              <div className="settings-copy">
                <span className="settings-label">{t("welfareDialog.claim")}</span>
                <span className="settings-hint">{t("welfareDialog.claimHint")}</span>
              </div>
              <Switch
                checked={claim}
                disabled={pending}
                label={t("welfareDialog.claim")}
                onChange={setClaim}
              />
            </div>
          </>
        )}

        {error ? (
          <div className="form-error" role="alert">
            <AlertCircle size={14} aria-hidden="true" />
            <span>{error}</span>
          </div>
        ) : null}

        {response ? (
          <div className="welfare-result">
            <div className="result-head">
              <span className="field-label">{t("welfareDialog.resultTitle")}</span>
              {outcomeRows.length > 0 ? (
                <Button size="sm" variant="ghost" onClick={onOpenLogs}>
                  {t("welfareDialog.openLogs")}
                </Button>
              ) : null}
            </div>
            {outcomeRows.length === 0 ? (
              <p className="section-note">{response.note ?? t("welfareDialog.noRoutines")}</p>
            ) : (
              outcomeRows.map((outcome) => {
                const name = accountNames[outcome.uid] || shortUid(outcome.uid);
                return (
                  <div className="result-row" key={outcome.uid}>
                    <div className="result-row-head">
                      <strong>{name}</strong>
                      {outcome.ok ? (
                        <Chip tone="green">{t("welfareDialog.completed")}</Chip>
                      ) : (
                        <Chip tone="danger">{t("welfareDialog.failed")}</Chip>
                      )}
                    </div>
                    <div className="result-chips">
                      {outcome.completed.map((routine) => (
                        <span className="result-chip result-done" key={`done-${routine}`}>
                          {labelForRoutine(routine, t)} · {t("welfareDialog.completed")}
                        </span>
                      ))}
                      {outcome.deferred.map((routine) => (
                        <span className="result-chip result-deferred" key={`deferred-${routine}`}>
                          {labelForRoutine(routine, t)} · {t("welfareDialog.deferred")}
                        </span>
                      ))}
                      {outcome.failed.map((routine) => (
                        <span className="result-chip result-failed" key={`failed-${routine}`}>
                          {labelForRoutine(routine, t)} · {t("welfareDialog.failed")}
                        </span>
                      ))}
                    </div>
                    {typeof outcome.earnedCredit === "number" && outcome.earnedCredit > 0 ? (
                      <p className="result-earned">
                        {t("welfareDialog.earned", { amount: outcome.earnedCredit })}
                      </p>
                    ) : null}
                    {outcome.error ? (
                      <div className="form-error" role="note">
                        <AlertCircle size={14} aria-hidden="true" />
                        <span>
                          {t("welfareDialog.error")}: {outcome.error}
                        </span>
                      </div>
                    ) : null}
                  </div>
                );
              })
            )}
          </div>
        ) : null}

        <div className="dialog-actions">
          <Button variant="secondary" disabled={pending} onClick={close}>
            {t("common.close")}
          </Button>
          {noTargets ? null : (
            <Button type="submit" variant="primary" disabled={pending}>
              {pending ? (
                <>
                  <Spinner size={12} />
                  {t("welfareDialog.running")}
                </>
              ) : (
                <>
                  <Play size={13} aria-hidden="true" />
                  {t("welfareDialog.start")}
                </>
              )}
            </Button>
          )}
        </div>
      </form>
    </Dialog>
  );
}

function labelForRoutine(
  name: string,
  t: (key: (typeof ROUTINE_KEYS)[RoutineName]) => string,
): string {
  const key = ROUTINE_KEYS[name as RoutineName];
  return key ? t(key) : name;
}
