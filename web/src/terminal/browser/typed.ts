// What was typed into kb's own field, as things to do in the field of the page. Pure.
//
// The field of kb is a real text field, so the keyboard of the phone, its suggestions, accents and paste all work as
// everywhere. It holds what was typed since the last key or tap that can have moved on. What changed in it is told as
// Backspace and text: the page's cursor stands after the last letter that was sent.

import type { TermBrowserEvent } from "../../api/generated/TermBrowserEvent";
import type { TermBrowserKey } from "../../api/generated/TermBrowserKey";

const words = typeof Intl.Segmenter === "function" ? new Intl.Segmenter(undefined, { granularity: "grapheme" }) : null;

/** The letters as a person counts them: one Backspace takes one. */
export function letters(text: string): string[] {
  return words === null ? Array.from(text) : Array.from(words.segment(text), (s) => s.segment);
}

export function changeOf(was: string, now: string): TermBrowserEvent[] {
  if (was === now) return [];
  const a = letters(was);
  const b = letters(now);
  let same = 0;
  while (same < a.length && same < b.length && a[same] === b[same]) same += 1;
  const out: TermBrowserEvent[] = a.slice(same).map(() => ({ kind: "key", key: "backspace" }));
  const text = b.slice(same).join("");
  if (text !== "") out.push({ kind: "text", text });
  return out;
}

export interface Pressed {
  key: string;
  shiftKey: boolean;
  ctrlKey: boolean;
  metaKey: boolean;
  altKey: boolean;
}

const ALWAYS: Readonly<Record<string, TermBrowserKey>> = {
  Enter: "enter",
  Escape: "escape",
  ArrowUp: "up",
  ArrowDown: "down",
  PageUp: "page_up",
  PageDown: "page_down",
};
/** They move or delete in kb's field while something stands in it. */
const WHEN_EMPTY: Readonly<Record<string, TermBrowserKey>> = {
  Backspace: "backspace",
  Delete: "delete",
  ArrowLeft: "left",
  ArrowRight: "right",
  Home: "home",
  End: "end",
};

/** The key of the page for a key that was pressed in kb's field; null: the field deals with it. */
export function keyOf(e: Pressed, empty: boolean): TermBrowserKey | null {
  if (e.altKey && !e.ctrlKey && !e.metaKey && e.key === "ArrowLeft") return "back";
  if ((e.ctrlKey || e.metaKey) && !e.altKey && e.key.toLowerCase() === "a") return empty ? "select_all" : null;
  if (e.ctrlKey || e.metaKey || e.altKey) return null;
  if (e.key === "Tab") return e.shiftKey ? "back_tab" : "tab";
  return ALWAYS[e.key] ?? (empty ? (WHEN_EMPTY[e.key] ?? null) : null);
}
