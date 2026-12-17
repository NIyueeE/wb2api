import { useCallback, useEffect, useState } from "react";

import {
  ApiError,
  api,
  clearSessionToken,
  sessionToken,
  setSessionExpiredHandler,
  setSessionToken,
} from "../api/client";
import type { PasswordChangeResponse } from "../api/types";
import { Button, Spinner } from "../components/ui";
import { ToastProvider } from "../components/Toast";
import { LoginScreen } from "../features/LoginScreen";
import { PasswordChangeForm } from "../features/PasswordChangeForm";
import { I18nProvider, useI18n } from "../i18n";
import { errorMessage } from "../lib/errors";
import { ThemeProvider } from "../theme";
import { AuthLayout } from "./AuthLayout";
import { ConsoleScreen } from "./ConsoleScreen";

type Phase = "boot" | "login" | "mustChange" | "console" | "unreachable";

interface NoticeState {
  key: "login.sessionExpired" | "login.passwordChanged";
  warning?: string;
}

function AuthGate() {
  const { t } = useI18n();
  const [phase, setPhase] = useState<Phase>("boot");
  const [notice, setNotice] = useState<NoticeState | null>(null);
  const [bootError, setBootError] = useState<string | null>(null);

  const checkSession = useCallback(async () => {
    setPhase("boot");
    setBootError(null);
    if (!sessionToken()) {
      setPhase("login");
      return;
    }
    try {
      const status = await api.sessionStatus();
      setPhase(status.mustChange ? "mustChange" : "console");
    } catch (error) {
      if (error instanceof ApiError && error.status === 401) {
        clearSessionToken();
        setPhase("login");
      } else {
        setBootError(errorMessage(error));
        setPhase("unreachable");
      }
    }
  }, []);

  useEffect(() => {
    void checkSession();
  }, [checkSession]);

  useEffect(() => {
    if (phase !== "console") {
      return;
    }
    // Only a mounted console owns the "session expired" transition. Unmounting
    // it on sign-out/password change also drops this handler, so a late 401
    // from an in-flight call cannot overwrite the intentional state.
    setSessionExpiredHandler(() => {
      setNotice({ key: "login.sessionExpired" });
      setPhase("login");
    });
    return () => setSessionExpiredHandler(null);
  }, [phase]);

  const handleLogin = useCallback(async (password: string) => {
    const result = await api.startSession(password);
    setSessionToken(result.token);
    setNotice(null);
    setPhase(result.mustChange ? "mustChange" : "console");
  }, []);

  const handleLogout = useCallback(async () => {
    try {
      await api.revokeSession();
    } catch {
      // The local token is cleared even when the server session was already gone.
    }
    clearSessionToken();
    setNotice(null);
    setPhase("login");
  }, []);

  const handlePasswordChanged = useCallback((response: PasswordChangeResponse) => {
    clearSessionToken();
    setNotice({ key: "login.passwordChanged", warning: response.warning });
    setPhase("login");
  }, []);

  if (phase === "boot") {
    return (
      <AuthLayout>
        <div className="auth-loading" role="status">
          <Spinner size={16} />
          <span>{t("auth.connecting")}</span>
        </div>
      </AuthLayout>
    );
  }

  if (phase === "unreachable") {
    return (
      <AuthLayout>
        <h1 className="auth-title">{t("auth.unreachableTitle")}</h1>
        <p className="auth-subtitle">{t("auth.unreachableBody")}</p>
        {bootError ? (
          <div className="form-error" role="alert">
            <code>{bootError}</code>
          </div>
        ) : null}
        <Button
          variant="primary"
          className="auth-submit"
          onClick={() => void checkSession()}
        >
          {t("auth.retry")}
        </Button>
      </AuthLayout>
    );
  }

  if (phase === "login") {
    const noticeText = notice
      ? `${t(notice.key)}${
          notice.warning ? ` ${t("password.warning", { warning: notice.warning })}` : ""
        }`
      : null;
    return <LoginScreen onLogin={handleLogin} notice={noticeText} />;
  }

  if (phase === "mustChange") {
    return (
      <AuthLayout>
        <h1 className="auth-title">{t("password.forceTitle")}</h1>
        <p className="auth-subtitle">{t("password.forceSubtitle")}</p>
        <PasswordChangeForm
          submitLabel={t("password.submit")}
          onDone={handlePasswordChanged}
        />
        <div className="auth-secondary">
          <button
            type="button"
            className="auth-link"
            onClick={() => void handleLogout()}
          >
            {t("topbar.signOut")}
          </button>
        </div>
      </AuthLayout>
    );
  }

  return (
    <ConsoleScreen
      onSignOut={() => void handleLogout()}
      onPasswordChanged={handlePasswordChanged}
    />
  );
}

export function App() {
  return (
    <ThemeProvider>
      <I18nProvider>
        <ToastProvider>
          <AuthGate />
        </ToastProvider>
      </I18nProvider>
    </ThemeProvider>
  );
}
