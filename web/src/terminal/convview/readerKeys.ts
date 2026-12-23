// The keys of the conversation reader. Pure: the caller scrolls, focuses and prevents.

export interface ReaderKey {
  readonly key: string;
  readonly shiftKey: boolean;
  readonly ctrlKey: boolean;
  readonly altKey: boolean;
  readonly metaKey: boolean;
  getModifierState?(name: string): boolean;
}

export type ReaderMove = "pageUp" | "pageDown" | "start" | "end";

const MOVES: Readonly<Record<string, ReaderMove>> = { PageUp: "pageUp", PageDown: "pageDown", Home: "start", End: "end" };

/** Shift + PageUp / PageDown / Home / End: the terminal's own scroll chords, which move the reader while it is open. */
export function readerMove(ev: ReaderKey): ReaderMove | null {
  if (!ev.shiftKey || ev.ctrlKey || ev.altKey || ev.metaKey) return null;
  return MOVES[ev.key] ?? null;
}

/**
 * What a key pressed inside the reader is for the prompt under it.
 *  - "type": one printable character; the caller sends it itself. A focus change alone is not enough:
 *    xterm in screen reader mode loses the character of a keydown it did not see.
 *  - "hand": a paste chord, a dead key or an input method; the browser finishes it in whatever has the
 *    keyboard, so the caller only gives the terminal the focus.
 *  - null: the reader's own key, or nobody's.
 * Two characters keep their use in the reader while no text is selected: Space scrolls, "/" opens Find.
 * Space on a control presses it.
 */
export function promptKey(ev: ReaderKey, at: { onControl: boolean; selection: boolean }): "type" | "hand" | null {
  if (ev.key === "Insert") return ev.shiftKey && !ev.ctrlKey && !ev.altKey && !ev.metaKey ? "hand" : null;
  const altGraph = ev.getModifierState?.("AltGraph") === true;
  if ((ev.ctrlKey || ev.metaKey) && !altGraph) return ev.key.toLowerCase() === "v" && !ev.altKey ? "hand" : null;
  if (ev.key === "Dead" || ev.key === "Process") return "hand";
  if (Array.from(ev.key).length !== 1) return null;
  // Alt with a letter, a digit or Space is a shortcut; any other character is what Option typed on a Mac.
  if (ev.altKey && !altGraph && /^[a-z0-9 ]$/i.test(ev.key)) return null;
  if (ev.key === " ") return at.selection && !at.onControl ? "type" : null;
  if (ev.key === "/") return at.selection ? "type" : null;
  return "type";
}
