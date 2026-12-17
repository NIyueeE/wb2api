import { AlertCircle, Info } from "lucide-react";
import { type FormEvent, useState } from "react";

import { ApiError } from "../api/client";
import { AuthLayout } from "../app/AuthLayout";
import { Button } from "../components/ui";
import { type TranslationKey, useI18n } from "../i18n";
import { errorMessage } from "../lib/errors";

function loginError(
  error: unknown,
  t: (key: TranslationKey, vars?: Record<string, string | number>) => string,
): string {
  if (error instanceof ApiError) {
    if (error.status === 401) {
      return t("login.wrongPassword");
    }
    if (error.status === 429) {
      return t("login.tooManyAttempts", { seconds: error.retryAfterSecs ?? 30 });
    }
    if (error.status === 0) {
      return t("errors.network");
    }
    return error.detail || t("errors.requestFailed");
  }
  return errorMessage(error);
}

export function LoginScreen({
  onLogin,
  notice,
}: {
  onLogin: (password: string, remember: boolean) => Promise<void>;
  notice: string | null;
}) {
  const { t } = useI18n();
  const [password, setPassword] = useState("");
  const [remember, setRemember] = useState(false);
  const [pending, setPending] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const submit = async (event: FormEvent) => {
    event.preventDefault();
    if (pending || !password) {
      return;
    }
    setPending(true);
    setError(null);
    try {
      await onLogin(password, remember);
    } catch (caught) {
      setError(loginError(caught, t));
    } finally {
      setPending(false);
    }
  };

  return (
    <AuthLayout>
      <h1 className="auth-title">{t("login.title")}</h1>
      <p className="auth-subtitle">{t("login.subtitle")}</p>
      {notice ? (
        <div className="auth-notice" role="status">
          <Info size={14} aria-hidden="true" />
          <span>{notice}</span>
        </div>
      ) : null}
      <form className="auth-form" onSubmit={(event) => void submit(event)}>
        <label className="field">
          <span className="field-label">{t("login.password")}</span>
          <input
            className="input"
            type="password"
            value={password}
            autoComplete="current-password"
            placeholder={t("login.passwordPlaceholder")}
            onChange={(event) => setPassword(event.target.value)}
          />
        </label>
        <label className="remember-row">
          <input
            type="checkbox"
            checked={remember}
            onChange={(event) => setRemember(event.target.checked)}
          />
          <span>{t("login.remember")}</span>
        </label>
        <p className="field-hint">{t("login.rememberHint")}</p>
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
          disabled={pending || !password}
        >
          {pending ? t("login.submitting") : t("login.submit")}
        </Button>
      </form>
      <p className="auth-foot">{t("login.firstRunHint")}</p>
    </AuthLayout>
  );
}
