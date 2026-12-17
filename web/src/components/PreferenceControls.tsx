import { ChevronDown, Monitor, Moon, Sun } from "lucide-react";

import { useI18n } from "../i18n";
import { useTheme, type ThemePref } from "../theme";
import { cx } from "../lib/cx";

const THEME_ICONS: Record<ThemePref, typeof Monitor> = {
  system: Monitor,
  light: Sun,
  dark: Moon,
};

export function PreferenceControls({ className }: { className?: string }) {
  const { lang, setLang, t } = useI18n();
  const { pref, setPref } = useTheme();
  const ThemeIcon = THEME_ICONS[pref];

  return (
    <div className={cx("pref-controls", className)}>
      <div
        className="lang-toggle"
        role="group"
        aria-label={t("topbar.language")}
      >
        <button
          type="button"
          className={cx("lang-option", lang === "zh" && "is-active")}
          aria-pressed={lang === "zh"}
          title={t("topbar.language")}
          onClick={() => setLang("zh")}
        >
          ZH
        </button>
        <button
          type="button"
          className={cx("lang-option", lang === "en" && "is-active")}
          aria-pressed={lang === "en"}
          title={t("topbar.language")}
          onClick={() => setLang("en")}
        >
          EN
        </button>
      </div>
      <label className="theme-select" title={t("topbar.theme")}>
        <ThemeIcon size={13} aria-hidden="true" />
        <select
          aria-label={t("topbar.theme")}
          value={pref}
          onChange={(event) => setPref(event.target.value as ThemePref)}
        >
          <option value="system">{t("theme.system")}</option>
          <option value="light">{t("theme.light")}</option>
          <option value="dark">{t("theme.dark")}</option>
        </select>
        <ChevronDown size={12} aria-hidden="true" />
      </label>
    </div>
  );
}
