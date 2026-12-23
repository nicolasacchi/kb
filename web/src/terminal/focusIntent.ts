// The keyboard follows the operator into the terminal they open.
//
// Every gesture that opens a terminal says which it is: `askFocus(id)` (a mouse or pen press, a launch,
// a choice in the switcher) or `dropFocusIntent()` (the keyboard in the terminals column, whose focus
// stays there). The panel of that terminal takes the request once, when its stream is live
// (`useFocusIntent`). A page that was not opened by such a gesture (a reload, a deep link, Back, a
// notification) has no request, so its focus stays where the browser puts it.
//
// A request is for ONE terminal, by id, and there is one at a time. It ends when it is taken, when
// another terminal is opened, on Back or Forward, and after a few seconds. It is void when the focus is
// by then somewhere the operator put it. It is kept in memory only.

import { useEffect, useRef, type MouseEvent } from "react";
import { opensHere } from "./hub/railModel";

/** A terminal that takes longer than this to come up is not given the keyboard any more. */
export const FOCUS_INTENT_MS = 5_000;

interface Intent {
  readonly id: string;
  /** What had the focus when the operator acted: focus that is still there has not been moved. */
  readonly from: Element | null;
  readonly timer: number;
}
let intent: Intent | null = null;
/** The live panels: a request for a terminal that is on screen already is taken at once. */
const panels = new Set<() => void>();

/** No terminal is to get the keyboard. */
export function dropFocusIntent(): void {
  if (intent === null) return;
  window.clearTimeout(intent.timer);
  window.removeEventListener("popstate", dropFocusIntent);
  intent = null;
}

/**
 * Terminal `id` gets the keyboard as soon as it can take it. Call it from the gesture, before the
 * navigation. `from` is what had the focus at the gesture, for a caller that navigates later (a launch).
 * On a touch device nothing is asked: focus there raises the soft keyboard.
 */
export function askFocus(id: string, from: Element | null = document.activeElement): void {
  dropFocusIntent();
  if (window.matchMedia?.("(pointer: coarse)").matches === true) return;
  intent = { id, from, timer: window.setTimeout(dropFocusIntent, FOCUS_INTENT_MS) };
  window.addEventListener("popstate", dropFocusIntent);
  for (const take of [...panels]) take();
}

/** The press was a finger's, also on a device whose main pointer is a mouse. */
export function byTouch(e: MouseEvent): boolean {
  return (e.nativeEvent as PointerEvent).pointerType === "touch";
}

/**
 * The click handler of a link or button that opens terminal `id`: a mouse or pen click asks for the
 * keyboard; Enter (a click with no press, `detail` 0) and a finger do not. A click that opens
 * elsewhere (a modifier key) changes nothing here.
 */
export function focusOnOpen(e: MouseEvent, id: string): void {
  if (!opensHere(e) || e.altKey) return;
  if (e.detail > 0 && !byTouch(e)) askFocus(id);
  else dropFocusIntent();
}

/** Take the request for `id`. False when there is none, or when the operator has put the focus elsewhere. */
function takeFocusIntent(id: string): boolean {
  if (intent === null || intent.id !== id) return false;
  const { from } = intent;
  dropFocusIntent();
  const at = document.activeElement;
  // The terminal's own row or mark gets the focus while the page changes (`useFocusAfterSwitch`, `focusOpened`).
  return at === null || at === document.body || at === from || (at as HTMLElement).dataset?.term === id;
}

/**
 * The key that opened the terminal may still be down: its repeats are not typed into the terminal.
 * Ends with that key's release, or with the next key pressed.
 */
function ignoreHeldKey(e: KeyboardEvent): void {
  if (e.type === "keydown" && e.repeat) {
    e.preventDefault();
    e.stopPropagation();
    return;
  }
  window.removeEventListener("keydown", ignoreHeldKey, true);
  window.removeEventListener("keyup", ignoreHeldKey, true);
}

/** The panel's side: while `ready`, a request for terminal `id` is taken by calling `focus`, once. */
export function useFocusIntent(id: string, ready: boolean, focus: () => void): void {
  const latest = useRef(focus);
  latest.current = focus;
  // Not a layout effect: the column moves the focus to the open terminal's row in one, and is done by now.
  useEffect(() => {
    if (!ready) return;
    const take = (): void => {
      if (!takeFocusIntent(id)) return;
      latest.current();
      window.addEventListener("keydown", ignoreHeldKey, true);
      window.addEventListener("keyup", ignoreHeldKey, true);
    };
    take();
    panels.add(take);
    return () => {
      panels.delete(take);
    };
  }, [id, ready]);
}
