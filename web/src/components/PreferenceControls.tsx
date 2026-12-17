import { Check, ChevronDown, Monitor, Moon, Sun } from "lucide-react";
import { useEffect, useRef } from "react";

import { type TranslationKey, useI18n } from "../i18n";
import { cx } from "../lib/cx";
import { type ThemePref, useTheme } from "../theme";

const THEME_ICONS: Record<ThemePref, typeof Monitor> = {
  system: Monitor,
  light: Sun,
  dark: Moon,
};

const THEME_OPTIONS: ReadonlyArray<ThemePref> = ["system", "light", "dark"];

const THEME_LABELS: Record<ThemePref, TranslationKey> = {
  system: "theme.system",
  light: "theme.light",
  dark: "theme.dark",
};

export function PreferenceControls({ className }: { className?: string }) {
  const { lang, setLang, t } = useI18n();
  const { pref, setPref } = useTheme();
  const ThemeIcon = THEME_ICONS[pref];
  const menuRef = useRef<HTMLDetailsElement>(null);

  useEffect(() => {
    const close = (event: Event) => {
      const node = menuRef.current;
      if (!node?.open) {
        return;
      }
      if (event.type === "keydown") {
        if ((event as KeyboardEvent).key === "Escape") {
          node.open = false;
        }
        return;
      }
      if (!node.contains(event.target as Node)) {
        node.open = false;
      }
    };
    document.addEventListener("pointerdown", close);
    document.addEventListener("keydown", close);
    return () => {
      document.removeEventListener("pointerdown", close);
      document.removeEventListener("keydown", close);
    };
  }, []);

  const chooseTheme = (value: ThemePref) => {
    setPref(value);
    const node = menuRef.current;
    if (node) {
      node.open = false;
      node.querySelector<HTMLElement>("summary")?.focus();
    }
  };

  return (
    <div className={cx("pref-controls", className)}>
      <fieldset className="lang-toggle" aria-label={t("topbar.language")}>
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
      </fieldset>
      <details className="theme-menu" ref={menuRef}>
        <summary className="theme-trigger" title={t("topbar.theme")}>
          <ThemeIcon size={13} aria-hidden="true" />
          <span className="theme-label">{t(THEME_LABELS[pref])}</span>
          <ChevronDown size={12} className="theme-chevron" aria-hidden="true" />
        </summary>
        <div className="menu-panel theme-menu-panel" role="menu" aria-label={t("topbar.theme")}>
          {THEME_OPTIONS.map((value) => {
            const Icon = THEME_ICONS[value];
            const active = value === pref;
            return (
              <button
                key={value}
                type="button"
                role="menuitemradio"
                aria-checked={active}
                className={cx("menu-item theme-menu-item", active && "is-active")}
                onClick={() => chooseTheme(value)}
              >
                <Icon size={14} aria-hidden="true" />
                <span className="theme-menu-text">{t(THEME_LABELS[value])}</span>
                {active ? (
                  <Check size={13} className="theme-menu-check" aria-hidden="true" />
                ) : null}
              </button>
            );
          })}
        </div>
      </details>
    </div>
  );
}
