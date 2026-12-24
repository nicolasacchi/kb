// Where one press starts a process or answers an agent, a press that was not meant for its target must not
// count: a tap on what has just come under the finger, and the repeat of a held key whose first press put the
// focus there.

import type { KeyboardEvent } from "react";

/** How long such targets must have stood still before a press counts. */
export const SETTLE_MS = 700;

let movedAt = -Infinity;

/** Such targets appeared, went or changed. One clock for the page: a list that goes moves the ones below it. */
export function targetsMoved(): void {
  movedAt = performance.now();
}

/** Whether they have stood still long enough. */
export function targetsSettled(): boolean {
  return performance.now() - movedAt >= SETTLE_MS;
}

/**
 * For `onKeyDownCapture` around the targets: the repeats of a held Enter or Space press nothing (a held Space
 * in a text field still types).
 */
export function ignoreHeldPress(e: KeyboardEvent): void {
  if (!e.repeat || (e.key !== "Enter" && (e.key !== " " || e.target instanceof HTMLInputElement))) return;
  e.preventDefault();
  e.stopPropagation();
}
