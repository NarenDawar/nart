import type { ReadingWidth, TextSize, ThemeChoice } from "../ipc/bindings";
import { applyTheme } from "./theme";

export interface Appearance {
  theme: ThemeChoice;
  textSize: TextSize;
  readingWidth: ReadingWidth;
}

export const DEFAULT_APPEARANCE: Appearance = {
  theme: "system",
  textSize: "medium",
  readingWidth: "medium",
};

const KEY = "moss.appearance";

const THEMES: readonly string[] = ["light", "dark", "system"];
const SIZES: readonly string[] = ["small", "medium", "large"];
const WIDTHS: readonly string[] = ["narrow", "medium", "wide"];

/**
 * The last appearance, kept in the browser so the next launch can paint it
 * before the settings have been read (no flash of the wrong theme). A
 * convenience only: the settings table is the truth, and anything unreadable
 * here falls back to the defaults.
 */
export function readCachedAppearance(): Appearance {
  try {
    const raw = localStorage.getItem(KEY);
    if (raw === null) return DEFAULT_APPEARANCE;
    const v = JSON.parse(raw) as Partial<Record<keyof Appearance, unknown>>;
    if (
      typeof v.theme === "string" &&
      THEMES.includes(v.theme) &&
      typeof v.textSize === "string" &&
      SIZES.includes(v.textSize) &&
      typeof v.readingWidth === "string" &&
      WIDTHS.includes(v.readingWidth)
    ) {
      return {
        theme: v.theme as ThemeChoice,
        textSize: v.textSize as TextSize,
        readingWidth: v.readingWidth as ReadingWidth,
      };
    }
  } catch {
    // Unreadable or blocked: use the defaults.
  }
  return DEFAULT_APPEARANCE;
}

/** Sets the theme, text size and reading width on the page, and remembers them. */
export function applyAppearance(a: Appearance, systemDark: boolean): void {
  applyTheme(a.theme, systemDark);
  const root = document.documentElement.dataset;
  root["textSize"] = a.textSize;
  root["readingWidth"] = a.readingWidth;
  try {
    localStorage.setItem(KEY, JSON.stringify(a));
  } catch {
    // Not remembered; the settings still hold it.
  }
}

let current: Appearance = DEFAULT_APPEARANCE;
let darkQuery: MediaQueryList | null = null;

/** Applies `a` now and keeps "match system" following the OS from here on. */
export function setAppearance(a: Appearance): void {
  current = a;
  // Not every environment can say (a test browser, for one): light then.
  if (darkQuery === null && typeof window.matchMedia === "function") {
    darkQuery = window.matchMedia("(prefers-color-scheme: dark)");
    darkQuery.addEventListener("change", (e) => {
      applyAppearance(current, e.matches);
    });
  }
  applyAppearance(a, darkQuery?.matches ?? false);
}
