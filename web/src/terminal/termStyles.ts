// TERMSTYLES - what colours a terminal is drawn in, in this browser.
//
// Two answers, kept apart. The KIND, light or dark, is a fact about one terminal: the program in it
// paints for one of the two, and on the other ground its own colours cannot be read. The STYLE is the
// reader's taste: one for terminals drawn light and one for those drawn dark. So a terminal never lands
// on a ground of the other kind only because a style was picked, and two browsers can each show it in
// their own style of the same kind.
//
// Everything here is browser-local, like the app's own theme. A change raises the app's own theme event
// (`THEME_APPLIED_EVENT`): whatever draws a terminal, or a part of one, already re-reads its colours on it.

import type { ITheme } from "@xterm/xterm";
import { THEME_APPLIED_EVENT, prefersLight } from "@kb/ui/themes/apply";
import { KBC_THEMES } from "@kb/ui/themes/registry.gen";
import { TERMINAL_TOKENS } from "@kb/ui/themes/terminal.gen";
import { readTheme } from "./theme";

export type TerminalKind = "light" | "dark";
export type KindMode = "app" | TerminalKind | "system";

/** The styles on offer: families of the theme registry, each with a light and a dark half. */
export const TERMINAL_STYLES = ["kb-classic", "github", "catppuccin", "solarized", "flexoki", "gruvbox", "modus"] as const;
/** "app" is the app's own theme, or its other half when the terminal is of the other kind. */
export type TerminalStyle = "app" | (typeof TERMINAL_STYLES)[number];

export interface TerminalColours {
  mode: KindMode;
  light: TerminalStyle;
  dark: TerminalStyle;
}

export const COLOURS_KEY = "kb.term.colours";
export const LOOKS_KEY = "kb.term.looks";
export const DEFAULT_COLOURS: TerminalColours = { mode: "app", light: "app", dark: "app" };
/** Single terminals remembered, the one chosen longest ago goes first. */
export const MAX_LOOKS = 64;
const ID_RE = /^[a-z0-9][a-z0-9-]{0,31}$/;

export const isKindMode = (v: unknown): v is KindMode => v === "app" || v === "light" || v === "dark" || v === "system";
const isStyle = (v: unknown): v is TerminalStyle => v === "app" || (TERMINAL_STYLES as readonly unknown[]).includes(v);

// ------------------------------------------------------------------ the stores

/** Read once, and again after another tab wrote. They also hold what a blocked storage did not take. */
let colours: TerminalColours | null = null;
let looks: Map<string, TerminalKind> | null = null;
let following = false;

function readJson(key: string): unknown {
  try {
    return JSON.parse(window.localStorage.getItem(key) ?? "null") as unknown;
  } catch {
    return null;
  }
}

function writeJson(key: string, value: unknown): void {
  try {
    if (value === null) window.localStorage.removeItem(key);
    else window.localStorage.setItem(key, JSON.stringify(value));
  } catch {
    // Private mode, or full: the choice lasts as long as the page.
  }
}

function changed(): void {
  window.dispatchEvent(new Event(THEME_APPLIED_EVENT));
}

/** Another tab's choice, and the system's own switch, reach the terminals of this page too. Bound once, on the first read. */
function follow(): void {
  if (following || typeof window === "undefined") return;
  following = true;
  window.addEventListener("storage", (e) => {
    if (e.key !== null && e.key !== COLOURS_KEY && e.key !== LOOKS_KEY) return;
    colours = null;
    looks = null;
    changed();
  });
  if (typeof window.matchMedia !== "function") return;
  // The app listens by itself while IT follows the system; here it may not.
  window.matchMedia("(prefers-color-scheme: light)").addEventListener?.("change", () => {
    if (terminalColours().mode === "system") changed();
  });
}

/** The setting. The same object until it changes. */
export function terminalColours(): TerminalColours {
  follow();
  if (colours === null) {
    const raw = readJson(COLOURS_KEY);
    const v = raw !== null && typeof raw === "object" ? (raw as Record<string, unknown>) : {};
    colours = {
      mode: isKindMode(v.mode) ? v.mode : DEFAULT_COLOURS.mode,
      // A style this build does not know (a newer one wrote it) is the app's.
      light: isStyle(v.light) ? v.light : DEFAULT_COLOURS.light,
      dark: isStyle(v.dark) ? v.dark : DEFAULT_COLOURS.dark,
    };
  }
  return colours;
}

export function setTerminalColours(next: Partial<TerminalColours>): void {
  const v = { ...terminalColours(), ...next };
  colours = v;
  writeJson(COLOURS_KEY, v.mode === "app" && v.light === "app" && v.dark === "app" ? null : v);
  changed();
}

function chosenLooks(): Map<string, TerminalKind> {
  follow();
  if (looks === null) {
    const raw = readJson(LOOKS_KEY);
    looks = new Map();
    for (const e of Array.isArray(raw) ? raw.slice(-MAX_LOOKS) : []) {
      if (!Array.isArray(e)) continue;
      const [id, kind] = e as unknown[];
      if (typeof id === "string" && ID_RE.test(id) && (kind === "light" || kind === "dark")) looks.set(id, kind);
    }
  }
  return looks;
}

// ------------------------------------------------------------------ light or dark

/** The theme the page wears. A page without one of ours (a test, a very old document) only says its kind. */
function pageTheme(): { id: string | null; family: string | null; kind: TerminalKind } {
  const root = document.documentElement;
  const id = root.getAttribute("data-kbc-theme");
  const theme = KBC_THEMES.find((t) => t.id === id);
  if (theme) return { id: theme.id, family: theme.family, kind: theme.appearance };
  const said = root.getAttribute("data-theme");
  return { id: null, family: null, kind: said === "light" || (said === "system" && prefersLight()) ? "light" : "dark" };
}

/** What the setting says for a terminal nobody chose for. */
function settingKind(): TerminalKind {
  const { mode } = terminalColours();
  if (mode === "app") return pageTheme().kind;
  if (mode === "system") return prefersLight() ? "light" : "dark";
  return mode;
}

/**
 * Whether terminal `termId` is drawn light or dark here. THE one answer: the screen, the box around it,
 * the Conversation view and the More menu all ask this function, so a source that knows better (what the
 * program itself was told) has one place to be added.
 */
export function terminalKind(termId: string): TerminalKind {
  return chosenLooks().get(termId) ?? settingKind();
}

/** Draw this one terminal light or dark, whatever the setting says. The setting's own answer needs no entry: it is followed again. */
export function setTerminalKind(termId: string, kind: TerminalKind): void {
  const map = chosenLooks();
  map.delete(termId);
  if (kind !== settingKind() && ID_RE.test(termId)) map.set(termId, kind);
  for (const id of map.keys()) {
    if (map.size <= MAX_LOOKS) break;
    map.delete(id);
  }
  writeJson(LOOKS_KEY, map.size === 0 ? null : [...map]);
  changed();
}

// ------------------------------------------------------------------ the style

const half = (family: string, kind: TerminalKind): string | null =>
  KBC_THEMES.find((t) => t.family === family && t.appearance === kind)?.id ?? null;

/** The theme a style stands for in terminals of this kind; null where the page wears none of ours. */
export function styleThemeId(style: TerminalStyle, kind: TerminalKind): string | null {
  if (style !== "app") return half(style, kind);
  const page = pageTheme();
  // The page's very theme, not the first of its family and kind: a family may hold two dark ones.
  if (page.kind === kind) return page.id;
  return half(page.family ?? "kb-classic", kind);
}

/** The theme terminal `termId` wears, and whether that is another one than the page's. */
export function terminalThemeId(termId: string): { id: string | null; other: boolean } {
  const kind = terminalKind(termId);
  const id = styleThemeId(terminalColours()[kind], kind);
  return { id, other: id !== null && id !== pageTheme().id };
}

/** xterm's palette for a theme of the registry; null (or an id it does not hold) reads the page's own tokens. */
export function xtermTheme(themeId: string | null, profileTheme: unknown = null): ITheme {
  const tokens = themeId === null ? undefined : TERMINAL_TOKENS[themeId];
  return tokens ? readTheme(profileTheme, { getPropertyValue: (name) => tokens[name] ?? "" }) : readTheme(profileTheme);
}

/** The palette terminal `termId` is drawn in. `profileTheme` is what its profile names, null when it names nothing. */
export function terminalTheme(termId: string, profileTheme: unknown = null): ITheme {
  return xtermTheme(terminalThemeId(termId).id, profileTheme);
}

/** Test seam: forget what is held in memory. */
export function resetTermStylesForTest(): void {
  colours = null;
  looks = null;
}
