import {
  createContext,
  useCallback,
  useContext,
  useEffect,
  useMemo,
  useState,
  type ReactNode,
} from "react";

export type ThemePref = "system" | "light" | "dark";
export type EffectiveTheme = "light" | "dark";

const THEME_KEY = "wb2api.theme";

interface ThemeValue {
  pref: ThemePref;
  effective: EffectiveTheme;
  setPref: (pref: ThemePref) => void;
}

const ThemeContext = createContext<ThemeValue | null>(null);

function mediaQuery(): MediaQueryList | null {
  if (typeof window === "undefined" || typeof window.matchMedia !== "function") {
    return null;
  }
  return window.matchMedia("(prefers-color-scheme: dark)");
}

function readPref(): ThemePref {
  try {
    const stored = localStorage.getItem(THEME_KEY);
    if (stored === "light" || stored === "dark" || stored === "system") {
      return stored;
    }
  } catch {
    // Storage can be disabled; use the system preference.
  }
  const fromRoot = document.documentElement.dataset.themePref;
  return fromRoot === "light" || fromRoot === "dark" ? fromRoot : "system";
}

function systemIsDark(): boolean {
  return mediaQuery()?.matches ?? false;
}

function applyTheme(pref: ThemePref, dark: boolean): EffectiveTheme {
  const effective: EffectiveTheme =
    pref === "system" ? (dark ? "dark" : "light") : pref;
  const root = document.documentElement;
  root.dataset.theme = effective;
  root.dataset.themePref = pref;
  return effective;
}

export function ThemeProvider({ children }: { children: ReactNode }) {
  const [pref, setPrefState] = useState<ThemePref>(readPref);
  const [systemDark, setSystemDark] = useState<boolean>(systemIsDark);

  useEffect(() => {
    const query = mediaQuery();
    if (!query) {
      return;
    }
    const onChange = (event: MediaQueryListEvent) => setSystemDark(event.matches);
    query.addEventListener("change", onChange);
    return () => query.removeEventListener("change", onChange);
  }, []);

  const effective: EffectiveTheme =
    pref === "system" ? (systemDark ? "dark" : "light") : pref;

  useEffect(() => {
    applyTheme(pref, systemDark);
  }, [pref, systemDark]);

  const setPref = useCallback((next: ThemePref) => {
    setPrefState(next);
    try {
      localStorage.setItem(THEME_KEY, next);
    } catch {
      // The choice still applies to this tab when storage is unavailable.
    }
  }, []);

  const value = useMemo<ThemeValue>(
    () => ({ pref, effective, setPref }),
    [pref, effective, setPref],
  );

  return <ThemeContext.Provider value={value}>{children}</ThemeContext.Provider>;
}

export function useTheme(): ThemeValue {
  const value = useContext(ThemeContext);
  if (!value) {
    throw new Error("useTheme must be used inside ThemeProvider");
  }
  return value;
}
