import type { ReactNode } from "react";

import { BrandMark } from "../components/Brand";
import { PreferenceControls } from "../components/PreferenceControls";
import { useI18n } from "../i18n";

export function AuthLayout({ children }: { children: ReactNode }) {
  const { t } = useI18n();
  return (
    <div className="auth-shell">
      <div className="auth-top">
        <PreferenceControls />
      </div>
      <main className="auth-card">
        <div className="auth-brand">
          <BrandMark size={42} />
          <div className="auth-brand-copy">
            <div className="auth-wordmark">wb2api</div>
            <div className="auth-tagline">{t("app.tagline")}</div>
          </div>
        </div>
        {children}
      </main>
    </div>
  );
}
