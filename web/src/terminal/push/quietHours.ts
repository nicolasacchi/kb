// The quiet hours in this browser: whether a notification of an open page may come up now.
//
// The hours are the operator's, the same on every device, and kept by the daemon (`TermPushQuiet`), which holds back
// the push messages itself. What a page raises by itself follows them here, on this browser's clock. Whether this
// device is left out of them is its own choice (`kb-term-push-always`); a copy goes to the daemon with the
// registration (`device.ts`).

import type { TermPushQuiet } from "../../api/generated/TermPushQuiet";

export const ALWAYS_KEY = "kb-term-push-always";
export const STEP_MINUTES = 15;
export const DAY_MINUTES = 24 * 60;

/** `This device always rings`. */
export function alwaysRings(): boolean {
  try {
    return window.localStorage.getItem(ALWAYS_KEY) === "1";
  } catch {
    return false;
  }
}

export function keepAlways(on: boolean): void {
  try {
    if (on) window.localStorage.setItem(ALWAYS_KEY, "1");
    else window.localStorage.removeItem(ALWAYS_KEY);
  } catch {
    // Without storage it stays as it is: the quiet hours count here.
  }
}

/** `07:30` for 450. */
export const clock = (minutes: number): string =>
  `${String(Math.floor(minutes / 60)).padStart(2, "0")}:${String(minutes % 60).padStart(2, "0")}`;

/** Whether these are the hours at `at`, as this browser's clock shows it. */
export function isQuiet(quiet: TermPushQuiet, at: Date): boolean {
  if (!quiet.on) return false;
  const now = at.getHours() * 60 + at.getMinutes();
  const after = now >= quiet.from;
  const before = now < quiet.to;
  return quiet.from < quiet.to ? after && before : after || before;
}

let known: TermPushQuiet | null = null;

/** Null: not known, or this daemon has none. */
export function setQuiet(quiet: TermPushQuiet | null): void {
  known = quiet;
}

/** Whether a browser notification may come up now. `question`: an agent asks something. */
export function mayRing(question: boolean, at: Date = new Date()): boolean {
  if (known === null || !isQuiet(known, at)) return true;
  return alwaysRings() || (question && known.questions);
}
