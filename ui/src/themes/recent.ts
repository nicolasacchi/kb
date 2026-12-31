// THEMES - the themes chosen last in this browser, for the top of the picker. A convenience only: nothing reads it to
// decide what a page wears.

export const RECENT_KEY = "kb:theme-recent";
const RECENT_MAX = 5;

/// Family ids, the one chosen last first. One this build does not know is no row of the picker.
export function loadRecentThemes(): readonly string[] {
  try {
    const raw = JSON.parse(window.localStorage.getItem(RECENT_KEY) ?? "null") as unknown;
    return Array.isArray(raw) ? raw.filter((f): f is string => typeof f === "string").slice(0, RECENT_MAX) : [];
  } catch {
    return [];
  }
}

export function rememberTheme(family: string): void {
  try {
    const next = [family, ...loadRecentThemes().filter((f) => f !== family)].slice(0, RECENT_MAX);
    window.localStorage.setItem(RECENT_KEY, JSON.stringify(next));
  } catch {
    // Private mode, or full: the list starts with the current theme alone.
  }
}
