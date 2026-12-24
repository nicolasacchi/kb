// The keyboard follows the operator into the terminal they open.
//
// Every gesture that opens a terminal says which it is: `askFocus(id)` (a mouse or pen press, a launch,
// a choice in the switcher) or `dropFocusIntent()` (the keyboard in the terminals column, whose focus
// stays there). The panel of that terminal takes the request once, when its stream is live
// (`useFocusIntent`). A page that was not opened by such a gesture (a reload, a deep link) has no request,
// so its focus stays where the browser puts it.
//
// A request is for ONE terminal, by id, and there is one at a time. It ends when it is taken, when
// another terminal is opened, on Back or Forward, and after a few seconds. It is void when the focus is
// by then somewhere the operator put it. It is kept in memory only. While it waits, the operator believes to
// be typing in that terminal: plain keys pressed where the gesture left the focus do nothing.
//
// The keyboard is always in the ACTIVE pane (`moveKeyboard`). When another pane becomes that and its terminal
// cannot take the keyboard yet, the pane's own frame has it: plain characters do nothing there
// (`split/SplitPanes.tsx`), so nothing reaches the wrong program and no shortcut of the page. The terminal
// takes it from its frame when it is live, however long that takes: the focus has not been moved since.
// It waits for a rest in the typing: an answer whose first key did nothing must not arrive as its Enter.

import { useEffect, useRef, type MouseEvent } from "react";
import { inTerminal } from "./barFocus";
import { isEditableTarget, isSingleKey } from "../lib/keymap";
import { opensHere } from "./hub/railModel";
import { paneCovered } from "./split/splitPage";

/** A terminal that takes longer than this to come up is not given the keyboard any more. */
export const FOCUS_INTENT_MS = 5_000;
/** The typing that did nothing has ended when no key came for this long. */
export const TYPING_REST_MS = 600;

/** The gesture of an opening that takes effect later (a launch): the operator may have moved on by then. */
export interface Press {
  /** What had the focus when the operator acted: focus that is still there has not been moved. */
  readonly from: Element | null;
  readonly touch: boolean;
}

interface Intent {
  readonly id: string;
  readonly from: Element | null;
  readonly timer: number;
}
let intent: Intent | null = null;
/** The live panels: a request for a terminal that is on screen already is taken at once. */
const panels = new Set<() => void>();
const offer = (): void => {
  for (const take of [...panels]) take();
};
/** Runs from a key that did nothing until the typing rests: no terminal takes the keyboard meanwhile. */
let typing: number | null = null;
const endTyping = (): void => {
  if (typing !== null) window.clearTimeout(typing);
  typing = null;
};

const nowhere = (el: Element | null): boolean => el === null || el === document.body;
const coarse = (): boolean => window.matchMedia?.("(pointer: coarse)").matches === true;

/** The pane whose frame `el` is. */
const frameOf = (el: Element | null): string | undefined => (el as HTMLElement | null)?.dataset?.kbPane;
/** The frame that has the focus gives it to its terminal when that is live. */
let frameTypes = false;

const MODIFIERS: ReadonlySet<string> = new Set(["Shift", "Alt", "Control", "Meta"]);

type Key = Pick<KeyboardEvent, "key" | "ctrlKey" | "altKey" | "metaKey" | "repeat" | "preventDefault" | "stopPropagation">;

/** A key pressed where nobody takes text, by an operator who believes to be typing in a terminal: plain ones do nothing. */
export function muteKey(e: Key): void {
  if (!e.repeat && !MODIFIERS.has(e.key)) {
    endTyping();
    typing = window.setTimeout(() => {
      endTyping();
      offer();
    }, TYPING_REST_MS);
  }
  if (!isSingleKey(e) && !(e.key === "Enter" && !e.ctrlKey && !e.altKey && !e.metaKey)) return;
  e.preventDefault();
  e.stopPropagation();
}

/** While a request waits: the keys on what the gesture was made with, on the terminal's row or mark, and on nothing. */
function muteWaiting(e: KeyboardEvent): void {
  const at = document.activeElement;
  if (intent === null || isEditableTarget(at)) return;
  if (nowhere(at) || at === intent.from || (at as HTMLElement).dataset?.term === intent.id) muteKey(e);
}

/** No terminal is to get the keyboard. */
export function dropFocusIntent(): void {
  if (intent === null) return;
  window.clearTimeout(intent.timer);
  window.removeEventListener("popstate", dropFocusIntent);
  window.removeEventListener("keydown", muteWaiting, true);
  intent = null;
}

/** The operator is typing on the terminal page: in a terminal, on the frame that stands for one, or in a text field. */
export function typesInTerminal(): boolean {
  const at = document.activeElement;
  return inTerminal(at) || (frameOf(at) !== undefined && frameTypes) || (isEditableTarget(at) && at!.closest(".kb-termshell") !== null);
}

/** Where the focus is while the active pane is about to change: what holds it may go with its pane. */
export interface FocusPlace {
  readonly el: Element | null;
  readonly pane: string | undefined;
  /** What is typed there goes to that pane's program, or would: its terminal, its Conversation view, its frame. */
  readonly types: boolean;
  readonly inTerminal: boolean;
}

export function focusPlace(): FocusPlace {
  const el = document.activeElement;
  const typed = typesInTerminal();
  return {
    el,
    pane: el?.closest<HTMLElement>("[data-kb-pane]")?.dataset.kbPane,
    types: typed || frameOf(el) !== undefined || (el?.closest(".kb-convview") ?? null) !== null,
    inTerminal: typed,
  };
}

/** The frame takes the focus. It can be focused only while it has it: a press on its empty space is no request. */
function focusFrame(frame: HTMLElement): boolean {
  endTyping();
  frame.tabIndex = -1;
  frame.setAttribute(
    "aria-description",
    `What you type goes nowhere until ${frameTypes ? "this terminal is ready" : "you choose this terminal"}. Press F6 to move to the title bar.`,
  );
  const unframe = (): void => {
    frame.removeAttribute("tabindex");
    frame.removeAttribute("aria-description");
  };
  frame.focus({ preventScroll: true });
  if (document.activeElement !== frame) {
    unframe();
    return false;
  }
  const left = (): void => {
    // The window lost the focus, not the frame.
    if (document.activeElement === frame) return;
    frame.removeEventListener("blur", left);
    unframe();
  };
  frame.addEventListener("blur", left);
  // A terminal that is live already takes it at once.
  offer();
  return true;
}

/** Pane `frame` was to give the keyboard to its terminal, which is not drawn yet: it has it until then. */
export function standIn(frame: HTMLElement): void {
  frameTypes = true;
  focusFrame(frame);
}

/**
 * Pane `id` has become the active one, and the focus was at `was`: when that is in another pane, it comes
 * along, to the terminal or to the frame that stands for it. `byItself`: the other terminal went, and nobody
 * chose this one, so the frame keeps the keyboard until the operator does. A control of the other pane that types nowhere
 * only loses it, so the page's one-key shortcuts go on working, unless the terminal was asked for.
 */
export function moveKeyboard(id: string, was: FocusPlace, byItself = false): void {
  const at = document.activeElement;
  const asked = intent?.id === id;
  if (!nowhere(at) && at !== was.el) return;
  if (was.pane === undefined ? !(asked && nowhere(at)) : was.pane === id) return;
  const leave = (): void => {
    if (!nowhere(document.activeElement)) (document.activeElement as HTMLElement).blur();
  };
  if (!was.types && !asked) return leave();
  // A touch device's soft keyboard comes up only for one who was typing.
  frameTypes = asked || (!byItself && (was.inTerminal || !coarse()));
  const frame = document.querySelector<HTMLElement>(`[data-kb-pane="${id}"]`);
  if (frame === null || focusFrame(frame)) return;
  leave();
  if ((document.fullscreenElement ?? null) === null) return;
  // Nothing outside a native full screen takes the focus, and it ends a moment after this.
  const mute = (e: KeyboardEvent): void => {
    if (nowhere(document.activeElement)) muteKey(e);
  };
  window.addEventListener("keydown", mute, true);
  document.addEventListener(
    "fullscreenchange",
    () => {
      window.removeEventListener("keydown", mute, true);
      if (nowhere(document.activeElement) && frame.isConnected) focusFrame(frame);
    },
    { once: true },
  );
}

/**
 * Terminal `id` gets the keyboard as soon as it can take it. Call it from the gesture, before the
 * navigation; a caller that opens later hands on the gesture's `press`. Nothing is asked for an operator
 * who has moved the focus since, nor after a finger's press or on a touch device, where focus raises the
 * soft keyboard; there the keyboard only goes on from one terminal to another.
 */
export function askFocus(id: string, press: Press = { from: document.activeElement, touch: false }): void {
  const typed = typesInTerminal();
  dropFocusIntent();
  const at = document.activeElement;
  if (press.touch || !(nowhere(at) || at === press.from)) return;
  if (!typed && coarse()) return;
  intent = { id, from: press.from, timer: window.setTimeout(dropFocusIntent, FOCUS_INTENT_MS) };
  window.addEventListener("popstate", dropFocusIntent);
  window.addEventListener("keydown", muteWaiting, true);
  endTyping();
  offer();
}

/** The press was a finger's, also on a device whose main pointer is a mouse. */
export function byTouch(e: MouseEvent): boolean {
  return (e.nativeEvent as PointerEvent).pointerType === "touch";
}

/** The press of a click whose terminal opens later. `from`: where the control puts the focus, if it moves it. */
export function pressOf(e: MouseEvent, from: Element | null = document.activeElement): Press {
  return { from, touch: byTouch(e) };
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

/**
 * Take the request for `id`, or the focus of its own frame. False when there is neither, or when the operator
 * has put the focus elsewhere. A pane that another one covers has a frame that offers it again.
 */
function takeFocusIntent(id: string): boolean {
  if (typing !== null) return false;
  if (frameOf(document.activeElement) === id) {
    const asked = intent?.id === id;
    if (asked) dropFocusIntent();
    return asked || frameTypes;
  }
  if (intent === null || intent.id !== id || paneCovered(id)) return false;
  const { from } = intent;
  dropFocusIntent();
  const at = document.activeElement;
  // The terminal's own row or mark gets the focus while the page changes (`useFocusAfterSwitch`, `focusOpened`).
  return at === null || at === document.body || at === from || (at as HTMLElement).dataset?.term === id;
}

/**
 * The key that opened the terminal may still be down: its repeats are not typed into the terminal. Ends
 * with the next key pressed, and not with a release: a repeat comes only from a key that is still down,
 * and what is released first may be the Shift or Alt it was pressed with.
 */
function ignoreHeldKey(e: KeyboardEvent): void {
  if (e.repeat) {
    e.preventDefault();
    e.stopPropagation();
  } else if (!MODIFIERS.has(e.key)) window.removeEventListener("keydown", ignoreHeldKey, true);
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
    };
    take();
    panels.add(take);
    return () => {
      panels.delete(take);
    };
  }, [id, ready]);
}
