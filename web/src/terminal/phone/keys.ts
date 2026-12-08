// T18 — the phone Drive key vocabulary.
//
// The SPA sends key NAMES only; the runner maps each to fixed bytes
// (`crates/kb-term/src/runner/keys.rs`, `named_key_bytes`) and the relay
// refuses any name outside its own copy of that list
// (`crates/kb-server/src/terminal/keys_allow.rs`, `NAMED_KEYS`). Three
// copies of one closed list is the price of a closed list; `keys.test.ts`
// reads the Rust copy and fails if this one drifts.

/** Every key name the relay forwards, in the runner table's order. */
export const KEY_NAMES = [
  "Esc",
  "Tab",
  "S-Tab",
  "Enter",
  "Up",
  "Down",
  "Right",
  "Left",
  "C-c",
  "C-d",
  "C-u",
  "BSpace",
  "Slash",
  "1",
  "2",
  "3",
  "4",
  "5",
  "6",
  "7",
  "8",
  "9",
  "y",
  "n",
] as const;

export type KeyName = (typeof KEY_NAMES)[number];

export function isKeyName(s: string): s is KeyName {
  return (KEY_NAMES as readonly string[]).includes(s);
}

/** The icon names a key can carry (a name of the shared `@kb/ui` icon set). */
export type KeyIcon = "ArrowUp" | "ArrowDown" | "ArrowLeft" | "Arrow" | "Backspace" | "Tab" | "Enter" | "Minus";

/**
 * One key-bar button. `label` is what is drawn as text (empty for an icon key), `icon` the glyph an icon key
 * draws instead, `aria` what a screen reader hears. PHUI-TERM: no unicode glyph is ever a label.
 */
export interface KeyBarKey {
  name: KeyName;
  label: string;
  aria: string;
  icon?: KeyIcon;
}

/**
 * The key bar, left to right (PHUI-TERM). Enter is the LAST entry on purpose: the bar pins it to the right edge
 * behind a hairline, apart from Backspace. Ctrl-C and Ctrl-D are holds, `/` also opens the command sheet on a hold.
 */
export const KEYBAR_KEYS: readonly KeyBarKey[] = [
  { name: "Esc", label: "Esc", aria: "Escape" },
  { name: "C-c", label: "Ctrl-C", aria: "Control C (hold to send)" },
  { name: "Left", label: "", aria: "Left", icon: "ArrowLeft" },
  { name: "Down", label: "", aria: "Down", icon: "ArrowDown" },
  { name: "Up", label: "", aria: "Up", icon: "ArrowUp" },
  { name: "Right", label: "", aria: "Right", icon: "Arrow" },
  { name: "Tab", label: "Tab", aria: "Tab" },
  { name: "S-Tab", label: "S-Tab", aria: "Shift Tab" },
  { name: "BSpace", label: "", aria: "Backspace", icon: "Backspace" },
  { name: "Slash", label: "/", aria: "Slash (hold for commands)" },
  { name: "C-d", label: "Ctrl-D", aria: "Control D (hold to send)" },
  { name: "C-u", label: "Ctrl-U", aria: "Control U" },
  { name: "Enter", label: "", aria: "Enter", icon: "Enter" },
];

/** The choice-bar buttons (Spec 7): digits 1-4 first, then 5-9 behind a disclosure, then y, n and the movers. */
export const CHOICE_DIGITS_PRIMARY: readonly KeyName[] = ["1", "2", "3", "4"];
export const CHOICE_DIGITS_MORE: readonly KeyName[] = ["5", "6", "7", "8", "9"];
export const CHOICE_ACTIONS: readonly KeyBarKey[] = [
  { name: "y", label: "y", aria: "Yes" },
  { name: "n", label: "n", aria: "No" },
  { name: "Enter", label: "", aria: "Enter", icon: "Enter" },
  { name: "Esc", label: "Esc", aria: "Escape" },
  { name: "Up", label: "", aria: "Up", icon: "ArrowUp" },
  { name: "Down", label: "", aria: "Down", icon: "ArrowDown" },
];

/**
 * PHIN2 - the bytes the runner writes for a key NAME (`named_key_bytes` in
 * `crates/kb-term/src/runner/keys.rs`), for the direct-typing path that sends
 * raw bytes over the WS instead of names over REST. `keys.test.ts` reads the
 * Rust table and fails on drift. The arrows follow the terminal's cursor-keys
 * mode (`ESC O x` in application mode, `ESC [ x` otherwise); the runner's table
 * is the normal-mode form.
 */
const KEY_BYTES: Readonly<Record<KeyName, string>> = {
  Esc: "\x1b",
  Tab: "\x09",
  "S-Tab": "\x1b[Z",
  Enter: "\x0d",
  Up: "\x1b[A",
  Down: "\x1b[B",
  Right: "\x1b[C",
  Left: "\x1b[D",
  "C-c": "\x03",
  "C-d": "\x04",
  "C-u": "\x15",
  BSpace: "\x7f",
  Slash: "/",
  "1": "1",
  "2": "2",
  "3": "3",
  "4": "4",
  "5": "5",
  "6": "6",
  "7": "7",
  "8": "8",
  "9": "9",
  y: "y",
  n: "n",
};

const ARROW_FINAL: Readonly<Partial<Record<KeyName, string>>> = { Up: "A", Down: "B", Right: "C", Left: "D" };

export function keyBytes(name: KeyName, appCursor: boolean): string {
  const f = ARROW_FINAL[name];
  if (f !== undefined) return `${appCursor ? "\x1bO" : "\x1b["}${f}`;
  return KEY_BYTES[name];
}

/** Ctrl+arrow (`ESC [ 1 ; 5 x`); null for any other key (Ctrl does not change it). */
export function ctrlArrowBytes(name: KeyName): string | null {
  const f = ARROW_FINAL[name];
  return f === undefined ? null : `\x1b[1;5${f}`;
}

/**
 * PHINPREF - Shift+Enter (a new line without sending) as the direct-typing path sends it: the CSI-u
 * sequence the desktop terminal panel already writes for Shift+Enter (`attachCustomKeyEventHandler`
 * in `TerminalPanel.tsx`; `keys.test.ts` reads that source and fails on drift). It is NOT a key name:
 * the REST list above is closed, so this exists on the raw WS path only.
 */
export const SHIFT_ENTER = "\x1b[13;2u";

export const NAV_KEY_NAMES = ["Home", "End", "PgUp", "PgDn", "Delete"] as const;
export type NavKeyName = (typeof NAV_KEY_NAMES)[number];

const NAV_BYTES: Readonly<Record<NavKeyName, string>> = {
  Home: "\x1b[H",
  End: "\x1b[F",
  PgUp: "\x1b[5~",
  PgDn: "\x1b[6~",
  Delete: "\x1b[3~",
};

/**
 * PHINPREF - Home, End, PgUp, PgDn and Delete for the direct-typing path (raw WS bytes). Home and End
 * follow the cursor-keys mode like the arrows (`ESC O H` / `ESC O F` in application mode); the
 * tilde keys do not. Deliberately outside `KEY_NAMES`/`KEYBAR_KEYS`: the runner's list is closed.
 */
export function navKeyBytes(name: NavKeyName, appCursor: boolean): string {
  if (appCursor && name === "Home") return "\x1bOH";
  if (appCursor && name === "End") return "\x1bOF";
  return NAV_BYTES[name];
}
