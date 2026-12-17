import {
  AlertTriangle,
  KeyRound,
  LockKeyhole,
  LogOut,
} from "lucide-react";

import { BrandMark } from "../components/Brand";
import { ActionMenu, MenuItem } from "../components/Menu";
import { PreferenceControls } from "../components/PreferenceControls";
import { Chip } from "../components/ui";
import { useI18n } from "../i18n";

export interface TopBarProps {
  version: string | null;
  apiOpen: boolean | null;
  onChangePassword: () => void;
  onSignOut: () => void;
}

export function TopBar({
  version,
  apiOpen,
  onChangePassword,
  onSignOut,
}: TopBarProps) {
  const { t } = useI18n();

  return (
    <header className="topbar">
      <div className="topbar-inner">
        <div className="brand">
          <BrandMark size={26} />
          <span className="brand-name">wb2api</span>
          {version ? (
            <span className="version-chip mono" title={t("topbar.version", { version })}>
              v{version}
            </span>
          ) : null}
        </div>
        <div className="topbar-right">
          {apiOpen !== null ? (
            <Chip
              tone={apiOpen ? "warn" : "green"}
              className="api-chip"
              icon={
                apiOpen ? (
                  <AlertTriangle size={11} aria-hidden="true" />
                ) : (
                  <LockKeyhole size={11} aria-hidden="true" />
                )
              }
            >
              <span
                title={
                  apiOpen ? t("topbar.apiOpenTitle") : t("topbar.apiRequiredTitle")
                }
              >
                {apiOpen ? t("topbar.apiOpen") : t("topbar.apiRequired")}
              </span>
            </Chip>
          ) : null}
          <PreferenceControls />
          <span className="topbar-divider" aria-hidden="true" />
          <ActionMenu>
            <MenuItem
              icon={<KeyRound size={14} aria-hidden="true" />}
              onSelect={onChangePassword}
            >
              {t("topbar.changePassword")}
            </MenuItem>
            <MenuItem
              danger
              icon={<LogOut size={14} aria-hidden="true" />}
              onSelect={onSignOut}
            >
              {t("topbar.signOut")}
            </MenuItem>
          </ActionMenu>
        </div>
      </div>
    </header>
  );
}
