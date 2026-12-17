import { AlertCircle } from "lucide-react";
import { type FormEvent, useState } from "react";

import { ApiError, api } from "../api/client";
import type { PasswordChangeResponse } from "../api/types";
import { Button } from "../components/ui";
import { type TranslationKey, useI18n } from "../i18n";
import { errorMessage } from "../lib/errors";

function passwordError(
  error: unknown,
  t: (key: TranslationKey, vars?: Record<string, string | number>) => string,
): string {
  if (error instanceof ApiError) {
    if (error.status === 401) {
      return t("password.currentWrong");
    }
    if (error.status === 429) {
      return t("errors.tooMany", { seconds: error.retryAfterSecs ?? 30 });
    }
    if (error.status === 0) {
      return t("errors.network");
    }
    return error.detail || t("errors.requestFailed");
  }
  return errorMessage(error);
}

export function PasswordChangeForm({
  submitLabel,
  onDone,
}: {
  submitLabel: string;
  onDone: (response: PasswordChangeResponse) => void;
}) {
  const { t } = useI18n();
  const [current, setCurrent] = useState("");
  const [next, setNext] = useState("");
  const [confirm, setConfirm] = useState("");
  const [pending, setPending] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const submitLabelText = pending ? t("password.submitting") : submitLabel;

  const submit = async (event: FormEvent) => {
    event.preventDefault();
    if (pending) {
      return;
    }
    setError(null);
    if ([...next].length < 12) {
      setError(t("password.tooShort"));
      return;
    }
    if (next !== confirm) {
      setError(t("password.mismatch"));
      return;
    }
    if (next === current) {
      setError(t("password.sameAsCurrent"));
      return;
    }
    setPending(true);
    try {
      const response = await api.changePassword(current, next);
      onDone(response);
    } catch (caught) {
      setError(passwordError(caught, t));
    } finally {
      setPending(false);
    }
  };

  return (
    <form className="auth-form" onSubmit={(event) => void submit(event)}>
      <label className="field">
        <span className="field-label">{t("password.current")}</span>
        <input
          className="input"
          type="password"
          value={current}
          autoComplete="current-password"
          data-autofocus
          onChange={(event) => setCurrent(event.target.value)}
        />
      </label>
      <label className="field">
        <span className="field-label">{t("password.new")}</span>
        <input
          className="input"
          type="password"
          value={next}
          autoComplete="new-password"
          onChange={(event) => setNext(event.target.value)}
        />
      </label>
      <label className="field">
        <span className="field-label">{t("password.confirm")}</span>
        <input
          className="input"
          type="password"
          value={confirm}
          autoComplete="new-password"
          onChange={(event) => setConfirm(event.target.value)}
        />
      </label>
      <p className="field-hint">{t("password.rule")}</p>
      {error ? (
        <div className="form-error" role="alert">
          <AlertCircle size={14} aria-hidden="true" />
          <span>{error}</span>
        </div>
      ) : null}
      <Button
        type="submit"
        variant="primary"
        className="auth-submit"
        disabled={pending || !current || !next || !confirm}
      >
        {submitLabelText}
      </Button>
    </form>
  );
}
