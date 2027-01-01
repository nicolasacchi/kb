// TERMUI - the keyboard's way out of the terminal, and where focus goes when a surface closes.
//
// A terminal takes every key (Tab, Shift+Tab and Esc go to the program), so one key is reserved for
// the reader: F6 moves focus from the terminal to the first control of its title bar (of the
// Conversation view's own bar while that view is full screen and the title bar is away), and F6
// anywhere else in the panel moves it back. It is never sent to the program. No harness in this
// repo binds it.
//
// A surface that closes (Find, the Icon guide, the command palette, the terminals list) gives focus
// back to the control that opened it; when that control is folded into More, to More; and to the
// terminal only when the reader opened it from the terminal with a shortcut.

/** What the terminal's input says about the way out (its `aria-description`), and the Icon guide's line. */
export const LEAVE_HINT = "Press F6 to move to the title bar. F6 there comes back to the terminal.";

/** F6 alone: the reader's key, not the program's. */
export function isLeaveKey(e: { key: string; ctrlKey?: boolean; altKey?: boolean; metaKey?: boolean; shiftKey?: boolean }): boolean {
  return e.key === "F6" && !e.ctrlKey && !e.altKey && !e.metaKey && !e.shiftKey;
}

/** Whether `el` is the terminal's own input: xterm's, or the phone layout's proxy. */
export function inTerminal(el: Element | null): boolean {
  return el !== null && el.closest(".xterm, .xterm-helper-textarea, [data-kb-term-input]") !== null;
}

/** Whether the focus is where a request sent from `from` left it, or nowhere: the operator has not moved on to something else. */
export function focusStayed(from: Element | null): boolean {
  const at = document.activeElement;
  return at === from || at === null || at === document.body;
}

/**
 * A key pressed in a dialog, or while a modal one is open and nothing in it has the focus: it is the
 * dialog's, not a chord of the page behind it.
 */
export function inDialog(target: EventTarget | null): boolean {
  if (target instanceof Element && target.closest('[role="dialog"], [aria-modal="true"]') !== null) return true;
  return document.querySelector('dialog[open][aria-modal="true"]') !== null;
}

/** `inDialog`, for a control that may be in a dialog itself (the phone's sheets): that one is no other dialog. */
export function inOtherDialog(target: EventTarget | null, own: Element | null): boolean {
  const around = (d: Element): boolean => own !== null && (d.contains(own) || own.contains(d));
  const at = target instanceof Element ? target.closest('[role="dialog"], [aria-modal="true"]') : null;
  if (at !== null && !around(at)) return true;
  const modal = document.querySelector('dialog[open][aria-modal="true"]');
  return modal !== null && !around(modal);
}

/**
 * Where a phone panel that opens puts the focus: on itself, unless the reader already is in the panels above it.
 * Its code can arrive after they have opened those and begun to type.
 */
export function phonePanelFocus(): "panel" | "none" {
  return document.activeElement?.closest(".kb-termshell__sheet") ? "none" : "panel";
}

/** Give `el` the focus; false when it cannot take it (folded out of sight, disabled, gone). */
function take(el: HTMLElement | null): boolean {
  if (el === null || !el.isConnected || (el as HTMLButtonElement).disabled === true) return false;
  el.focus({ preventScroll: true });
  return document.activeElement === el;
}

/**
 * Focus the first control of `bar` that can take it, in reading order (a control that is folded out
 * of sight cannot). False when none could.
 */
export function focusFirstControl(bar: ParentNode | null): boolean {
  if (bar === null) return false;
  for (const el of Array.from(bar.querySelectorAll<HTMLElement>("button, input, select, textarea, a[href]"))) {
    if (el.getAttribute("tabindex") === "-1" || el.closest("[hidden]") !== null) continue;
    if (take(el)) return true;
  }
  return false;
}

/**
 * F6 in the terminal: focus leaves `input` for its panel's title bar. The desktop bar gives its
 * first control; the phone's bar gives More, the control every other one is reached from. While
 * the Conversation view is full screen the title bar is not drawn: the view's own bar, which has
 * Close, gives its first control instead.
 */
export function leaveTerminal(input: Element): boolean {
  const panel = input.closest('[data-testid="kb-terminal"]') ?? document;
  return (
    take(panel.querySelector<HTMLElement>('[data-testid="kb-term-phone-more"]')) ||
    focusFirstControl(panel.querySelector(".kb-term__bar")) ||
    focusFirstControl(panel.querySelector(".kb-convview__bar"))
  );
}

/**
 * F6 in a panel whose terminal is under an agent that is open larger: that view has the keyboard in its place. From the
 * view to the title bar, from anywhere else to the view. False without one.
 */
export function leaveAgentLarge(panel: Element, at: Element): boolean {
  const view = panel.querySelector<HTMLElement>('[data-testid="agent-large"]');
  if (view === null) return false;
  if (view.contains(at)) focusFirstControl(panel.querySelector(".kb-term__bar"));
  else take(view);
  return true;
}

/**
 * Give focus back to the control `testId` inside `scope` (the panel), or to its More button when
 * that control is folded or gone. False when neither could take it (a bar with no More, or one
 * that is out of sight while Find has it): the caller decides what is left.
 */
export function focusBack(scope: ParentNode | null, testId: string | null): boolean {
  if (scope === null) return false;
  const find = (id: string): HTMLElement | null => scope.querySelector<HTMLElement>(`[data-testid="${id}"]`);
  return (testId !== null && take(find(testId))) || take(find("kb-term-more"));
}

/**
 * The input of the terminal that can really type, inside `scope` (the panel; the page for a caller
 * outside one): the phone layout's proxy when direct typing has one, else xterm's own textarea,
 * unless that one is read-only. The phone makes it read-only with no input mode: focus there drops
 * the soft keyboard and what is typed goes nowhere. Null when nothing can type.
 */
export function typingInput(scope: ParentNode | null): HTMLElement | null {
  const root = scope ?? document;
  const proxy = root.querySelector<HTMLElement>("[data-kb-term-input]");
  if (proxy !== null) return proxy;
  const own = root.querySelector<HTMLTextAreaElement>(".xterm-helper-textarea");
  return own !== null && !own.readOnly ? own : null;
}

/** Give the keyboard to the terminal's typing input inside `scope`. False when there is none. */
export function focusTerminal(scope: ParentNode | null): boolean {
  return take(typingInput(scope));
}
