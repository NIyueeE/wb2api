// Runs before styles paint: resolves the effective theme and language without
// waiting for the React bundle. Preferences are local to this browser; the
// gateway never stores them. Keep this file dependency-free and CSP-friendly.
(() => {
  const root = document.documentElement;
  try {
    const pref = localStorage.getItem("wb2api.theme") || "system";
    const systemDark =
      typeof window.matchMedia === "function" &&
      window.matchMedia("(prefers-color-scheme: dark)").matches;
    const effective = pref === "dark" || (pref !== "light" && systemDark) ? "dark" : "light";
    root.dataset.theme = effective;
    root.dataset.themePref = pref === "light" || pref === "dark" ? pref : "system";
    let lang = localStorage.getItem("wb2api.lang");
    if (lang !== "zh" && lang !== "en") {
      lang = (navigator.language || "").toLowerCase().startsWith("zh") ? "zh" : "en";
    }
    root.lang = lang === "zh" ? "zh-CN" : "en";
  } catch {
    root.dataset.theme = "light";
    root.dataset.themePref = "system";
  }
})();
