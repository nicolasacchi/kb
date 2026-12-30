// FUTERMFULL — the desktop input state and the copy/paste key table. Pure.

/** The chip beside the panel title: where keys go right now. */
export function inputLabel(focused: boolean): "typing" | "click to type" {
  return focused ? "typing" : "click to type";
}

export interface KeyLike {
  type: string;
  key: string;
  ctrlKey: boolean;
  metaKey: boolean;
  shiftKey: boolean;
  altKey: boolean;
}

/**
 * What a key does about the clipboard:
 * - "copy": copy the selection, send nothing (Ctrl/Cmd+C WITH a selection;
 *   Ctrl/Cmd+Shift+C always);
 * - "paste": leave the key to the browser's paste event, send nothing (Ctrl/Cmd+V, with or without
 *   Shift). Left to xterm, a plain Ctrl+V is sent as 0x16 and cancelled, and the browser never
 *   pastes; and browsers take pictures out of a Ctrl+Shift+V, so the plain key is the one that
 *   brings a picture;
 * - "pass": everything else, notably Ctrl+C WITHOUT a selection, which is ^C.
 *
 * `keepsV`: the program has a use of its own for the key without Shift (vim, nano, less: a full
 * screen program that did not ask for the mouse), so that one passes.
 */
export function clipboardAction(ev: KeyLike, hasSelection: boolean, keepsV = false): "copy" | "paste" | "pass" {
  if (ev.type !== "keydown" || ev.altKey) return "pass";
  const mod = ev.ctrlKey || ev.metaKey;
  if (!mod) return "pass";
  const k = ev.key.toLowerCase();
  if (k === "c") {
    if (ev.shiftKey) return "copy";
    return hasSelection ? "copy" : "pass";
  }
  if (k === "v") return keepsV && !ev.shiftKey ? "pass" : "paste";
  return "pass";
}

/** Ctrl/Cmd+C without Shift or Alt, on the way down. */
export function isPlainCopy(ev: KeyLike): boolean {
  return ev.type === "keydown" && !ev.altKey && !ev.shiftKey && (ev.ctrlKey || ev.metaKey) && ev.key.toLowerCase() === "c";
}

/** What `selectionCovered` reads of the Terminal. */
export interface SelectionTerm {
  rows: number;
  element?: HTMLElement;
  buffer: { active: { viewportY: number } };
  getSelectionPosition(): { start: { x: number; y: number }; end: { x: number; y: number } } | undefined;
}

/**
 * The terminal's selection lies wholly above `edge` (px from the top of the window), under what covers the upper
 * part of the screen. False when there is none, or when nothing says where it is.
 */
export function selectionCovered(term: SelectionTerm, edge: number | null): boolean {
  if (edge === null) return false;
  const range = term.getSelectionPosition?.();
  const screen = term.element?.querySelector(".xterm-screen")?.getBoundingClientRect();
  if (!range || !screen || !(screen.height > 0) || !(term.rows > 0)) return false;
  // Rows of the buffer, from 0. A range that ends before the first column of a row does not hold that row.
  const { start, end } = range;
  const last = end.x === 0 && end.y > start.y ? end.y - 1 : end.y;
  // The middle of the last selected row: a row cut by the edge counts by its larger part.
  return screen.top + ((last - term.buffer.active.viewportY + 0.5) * screen.height) / term.rows < edge;
}

/** The view is scrolled up from the live bottom. */
export function scrolledUp(buf: { viewportY: number; baseY: number }): boolean {
  return buf.viewportY < buf.baseY;
}
