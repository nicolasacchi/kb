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
//
// What the program was told comes from the daemon's list (`toldLook.ts`) and is the terminal's kind. Only a
// program that does not follow a change can be drawn against it, and only when the reader says so here.

import type { ITheme } from "@xterm/xterm";
import { DEFAULT_FAMILY, THEME_APPLIED_EVENT, prefersLight } from "@kb/ui/themes/apply";
import { THEME_INDEX } from "@kb/ui/themes/index.gen";
import { lookTokens } from "@kb/ui/themes/lookTokens";
import { keepLook, loadLook, lookReady, themeRef } from "@kb/ui/themes/looks";
import { TERMINAL_TOKENS } from "@kb/ui/themes/terminal.gen";
import { readTheme } from "./theme";
import { isTelling, subscribeLooks, toldLook, type Told } from "./toldLook";

export type TerminalKind = "light" | "dark";
export type KindMode = "app" | TerminalKind | "system";

/** The styles shown first: families of the theme registry, each with a light and a dark half. Every other family can be named too. */
export const TERMINAL_STYLES = ["kb-classic", "github", "catppuccin", "solarized", "flexoki", "gruvbox", "modus"] as const;
/** A family of the registry, or "app": the app's own theme, or its other half when the terminal is of the other kind. */
export type TerminalStyle = string;

export interface TerminalColours {
  mode: KindMode;
  light: TerminalStyle;
  dark: TerminalStyle;
  /** Set: terminals started from this browser leave Claude and omp on the theme they are set to. */
  ownTheme?: true;
}

/** What was chosen for one terminal. "setting": drawn as the setting says, whatever its program paints for. */
type Choice = TerminalKind | "setting";

export const COLOURS_KEY = "kb.term.colours";
export const LOOKS_KEY = "kb.term.looks";
export const DEFAULT_COLOURS: TerminalColours = { mode: "app", light: "app", dark: "app" };
/** Single terminals remembered, the one chosen longest ago goes first. */
export const MAX_LOOKS = 64;
const ID_RE = /^[a-z0-9][a-z0-9-]{0,31}$/;

export const isKindMode = (v: unknown): v is KindMode => v === "app" || v === "light" || v === "dark" || v === "system";
const isStyle = (v: unknown): v is TerminalStyle => v === "app" || THEME_INDEX.some((t) => t.family === v);

// ------------------------------------------------------------------ the stores

/** Read once, and again after another tab wrote. They also hold what a blocked storage did not take. */
let colours: TerminalColours | null = null;
let looks: Map<string, Choice> | null = null;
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
  subscribeLooks(() => {
    dropOverruled();
    changed();
  });
  dropOverruled();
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
      ...(v.ownTheme === true ? { ownTheme: true as const } : {}),
    };
  }
  return colours;
}

export function setTerminalColours(next: Partial<TerminalColours>): void {
  const v = { ...terminalColours(), ...next };
  colours = v;
  writeJson(COLOURS_KEY, v.mode === "app" && v.light === "app" && v.dark === "app" && !v.ownTheme ? null : v);
  // One this page has already, since it was tried as the app's theme, is not loaded below, so it is kept here.
  for (const kind of ["light", "dark"] as const) {
    const id = lookId(v[kind], kind);
    if (id !== undefined && lookReady(id)) keepLook(id);
  }
  changed();
}

function chosenLooks(): Map<string, Choice> {
  follow();
  if (looks === null) {
    const raw = readJson(LOOKS_KEY);
    looks = new Map();
    for (const e of Array.isArray(raw) ? raw.slice(-MAX_LOOKS) : []) {
      if (!Array.isArray(e)) continue;
      const [id, kind] = e as unknown[];
      if (typeof id === "string" && ID_RE.test(id) && (kind === "light" || kind === "dark" || kind === "setting")) looks.set(id, kind);
    }
  }
  return looks;
}

function writeLooks(map: Map<string, Choice>): void {
  writeJson(LOOKS_KEY, map.size === 0 ? null : [...map]);
}

/**
 * A program that follows was told another kind than the one chosen here (by another device): the choice is over. Kept,
 * it would show nowhere and still hold the terminal back at the next change of the theme.
 */
function dropOverruled(): void {
  const map = chosenLooks();
  const before = map.size;
  for (const [id, choice] of map) {
    const told = toldLook(id);
    if (told !== null && told.follows && told.look !== choice && !isTelling(id)) map.delete(id);
  }
  if (map.size !== before) writeLooks(map);
}

// ------------------------------------------------------------------ light or dark

/** The theme the page wears. A page without one of ours (a test, a very old document) only says its kind. */
function pageTheme(): { id: string | null; family: string | null; kind: TerminalKind } {
  const root = document.documentElement;
  const id = root.getAttribute("data-kbc-theme");
  const theme = themeRef(id);
  // A family without a look for the page's kind has another's stand in for it (`apply.ts`); its own is still the one
  // for a terminal of the other kind.
  if (theme) return { id: theme.id, family: root.getAttribute("data-kbc-family") ?? theme.family, kind: theme.appearance };
  const said = root.getAttribute("data-theme");
  return { id: null, family: null, kind: said === "light" || (said === "system" && prefersLight()) ? "light" : "dark" };
}

/** What the setting says for a terminal nobody chose for, and what a new one starts with. */
export function settingKind(): TerminalKind {
  const { mode } = terminalColours();
  if (mode === "app") return pageTheme().kind;
  if (mode === "system") return prefersLight() ? "light" : "dark";
  return mode;
}

/**
 * What the program in `termId` paints for, or null when that is not known. With the switch off, Claude and omp are on
 * a theme of their own: the word they were started with says nothing about their colours, so the setting decides.
 */
function paintsFor(termId: string): Told | null {
  const told = toldLook(termId);
  return told !== null && told.themed && !told.follows && terminalColours().ownTheme ? null : told;
}

/**
 * Whether terminal `termId` is drawn light or dark here. THE one answer: the screen, the box around it,
 * the Conversation view and the More menu all ask this function. A program that follows is always drawn as it was
 * told. One that does not is drawn as it was told until the reader chose here. Without a word from the daemon (an
 * older runner, an ended terminal) there is the choice and the setting.
 */
export function terminalKind(termId: string): TerminalKind {
  const choice = chosenLooks().get(termId);
  const told = paintsFor(termId);
  if (told !== null && (told.follows || choice === undefined)) return told.look;
  return choice === undefined || choice === "setting" ? settingKind() : choice;
}

/** Whether light or dark was chosen for this one terminal: a change of the theme then leaves it alone. */
export function isKindChosen(termId: string): boolean {
  const choice = chosenLooks().get(termId);
  return choice === "light" || choice === "dark";
}

/**
 * What the program of `termId` starts with when it is started again: what was chosen for it, else the setting. Not
 * what the old one was told: it kept that only until now.
 */
export function nextKind(termId: string): TerminalKind {
  const choice = chosenLooks().get(termId);
  return choice === "light" || choice === "dark" ? choice : settingKind();
}

/**
 * The kind the program in `termId` keeps while the setting asks for the other one, or null when there is nothing to
 * say: it follows, it is of the right kind, or the reader has chosen.
 */
export function keptKind(termId: string): TerminalKind | null {
  const told = paintsFor(termId);
  if (told === null || told.follows || chosenLooks().has(termId)) return null;
  return told.look === settingKind() ? null : told.look;
}

/**
 * The kind of a terminal that follows, while the setting asks for the other one and nobody chose here: the theme
 * changed on a page without it, or another device changed the terminal. Nothing changes it by itself, so it is said.
 */
export function otherKind(termId: string): TerminalKind | null {
  const told = toldLook(termId);
  if (told === null || !told.follows || isTelling(termId) || isKindChosen(termId)) return null;
  return told.look === settingKind() ? null : told.look;
}

/**
 * Draw this one terminal light or dark, whatever the setting says. The setting's own answer needs no entry: it is
 * followed again. Except for a program that keeps the other kind, where "as the setting says" is a choice too.
 */
export function setTerminalKind(termId: string, kind: TerminalKind): void {
  const map = chosenLooks();
  map.delete(termId);
  const told = paintsFor(termId);
  const against = told !== null && !told.follows && told.look !== kind;
  const choice: Choice | null = kind !== settingKind() ? kind : against ? "setting" : null;
  if (choice !== null && ID_RE.test(termId)) map.set(termId, choice);
  for (const id of map.keys()) {
    if (map.size <= MAX_LOOKS) break;
    map.delete(id);
  }
  writeLooks(map);
  changed();
}

// ------------------------------------------------------------------ the style

const lookId = (family: string, kind: TerminalKind): string | undefined => THEME_INDEX.find((t) => t.family === family && t.appearance === kind)?.id;

/** Looks being loaded for a terminal: every part of a page that draws one asks, and one answer goes to all of them. */
const awaited = new Set<string>();

/**
 * The look of a family for this kind; the app's default one where the family has none. A look that has to be loaded is
 * the default's too until it is here, and everything that draws a terminal asks again then.
 */
function half(family: string, kind: TerminalKind): string | null {
  const byDefault = `${DEFAULT_FAMILY}-${kind}`;
  const id = lookId(family, kind);
  if (id === undefined) return byDefault;
  if (lookReady(id)) return id;
  if (awaited.has(id)) return byDefault;
  awaited.add(id);
  void loadLook(id).then((ok) => {
    awaited.delete(id);
    if (!ok) return;
    keepLook(id);
    changed();
  });
  return byDefault;
}

/** The theme a style stands for in terminals of this kind; null where the page wears none of ours. */
export function styleThemeId(style: TerminalStyle, kind: TerminalKind): string | null {
  if (style !== "app") return half(style, kind);
  const page = pageTheme();
  // The page's very theme, not the first of its family and kind: a family may hold two dark ones.
  if (page.kind === kind) return page.id;
  return half(page.family ?? DEFAULT_FAMILY, kind);
}

/** The theme terminal `termId` wears, and whether that is another one than the page's. */
export function terminalThemeId(termId: string): { id: string | null; other: boolean } {
  const kind = terminalKind(termId);
  const id = styleThemeId(terminalColours()[kind], kind);
  return { id, other: id !== null && id !== pageTheme().id };
}

/** xterm's palette for a theme of the registry; null (or an id it does not hold) reads the page's own tokens. */
export function xtermTheme(themeId: string | null, profileTheme: unknown = null): ITheme {
  const tokens = themeId === null ? undefined : (TERMINAL_TOKENS[themeId] ?? lookTokens(themeId));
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
