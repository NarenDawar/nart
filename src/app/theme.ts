export type ThemePref = "light" | "dark" | "system";
export type Theme = "light" | "dark";

/** Resolves the preference against the OS setting and sets `data-theme` on `<html>`. */
export function applyTheme(pref: ThemePref, systemDark: boolean): Theme {
  const theme: Theme = pref === "system" ? (systemDark ? "dark" : "light") : pref;
  document.documentElement.dataset["theme"] = theme;
  return theme;
}
