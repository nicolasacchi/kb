// LOOKLIVE - when this browser tells a terminal light or dark, and what it says.
//
// - A launch and a resume carry what this page would draw the terminal in.
// - A running terminal is told when somebody chose for it (More > Colours), and when the theme REALLY changed here,
//   by hand or by the system, while the terminal is on screen. Opening one, coming back to the tab, a reconnect and
//   a word that came from another device say nothing. That is why two devices in different themes cannot flip a
//   terminal back and forth: each change of a theme is sent once, by the device it happened on. A terminal that is of
//   the other kind for one of these reasons says so, with a button (`KeepsColours.tsx`).
//
// Only a program that follows is told. The other ones would keep their colours and only lose the matching ground
// (`KeepsColours.tsx` says it and offers the ways out).

import { THEME_APPLIED_EVENT } from "@kb/ui/themes/apply";
import { setTermLook, TermsApiError, type LaunchBody } from "../api/terms";
import { toast } from "../lib/toast";
import { isKindChosen, nextKind, setTerminalKind, settingKind, terminalColours, type TerminalKind } from "./termStyles";
import { expectLook, settleLook, takesLook, toldLook, type Look } from "./toldLook";

export interface LookAsk {
  look: Look;
  own_theme?: true;
}

const ask = (look: Look): LookAsk => (terminalColours().ownTheme ? { look, own_theme: true } : { look });

/** A launch with the look of this page, or with `look`. As it was for a runner that takes none. */
export function withLook<B extends Omit<LaunchBody, "cwd">>(body: B, look: Look = settingKind()): B {
  return takesLook() ? { ...body, ...ask(look) } : body;
}

/** The look this page draws a terminal in that is opened from here, or null for a runner that takes none. */
export const pageLook = (): LookAsk | null => (takesLook() ? ask(settingKind()) : null);

/** What a resume of `termId` says, or null for a runner that takes no look. */
export function resumeLook(termId: string, look: Look = nextKind(termId)): LookAsk | null {
  return takesLook() ? ask(look) : null;
}

// ------------------------------------------------------------------ telling a running one

interface Telling {
  want: Look;
  done: Promise<boolean>;
}
const telling = new Map<string, Telling>();

function failure(e: unknown): string {
  if (e instanceof TermsApiError && e.status === 409) return "the terminal runner on the host is too old";
  if (e instanceof TermsApiError && e.status === 404) return "the terminal is gone";
  return e instanceof Error ? e.message : String(e);
}

/** One request at a time for each terminal, and the last wish wins: two quick changes cannot arrive the wrong way round. */
async function send(termId: string, held: Look, job: Telling): Promise<boolean> {
  try {
    while (job.want !== held) {
      const look = job.want;
      await setTermLook(termId, look);
      held = look;
    }
    return true;
  } catch (e) {
    toast.err(`The terminal did not change its colours: ${failure(e)}`);
    return false;
  } finally {
    telling.delete(termId);
    settleLook(termId, held);
  }
}

/** Drawn at once; back to what it was when the terminal could not be told. */
function tell(termId: string, look: Look): Promise<boolean> {
  const running = telling.get(termId);
  const held = toldLook(termId)?.look ?? look;
  expectLook(termId, look);
  if (running !== undefined) {
    running.want = look;
    return running.done;
  }
  const job: Telling = { want: look, done: Promise.resolve(true) };
  telling.set(termId, job);
  job.done = send(termId, held, job);
  return job.done;
}

/** The reader chose light or dark for this terminal. */
export function chooseKind(termId: string, kind: TerminalKind): void {
  const told = toldLook(termId);
  if (told === null || !told.follows || told.look === kind) {
    setTerminalKind(termId, kind);
    return;
  }
  // The choice is kept once it is true: kept after a failure, it would hold the terminal back at the next change.
  void tell(termId, kind).then((ok) => {
    if (ok) setTerminalKind(termId, kind);
  });
}

// ------------------------------------------------------------------ a real change of the theme

/** The system's switch is reported to a tab that slept when it wakes. That is somebody coming back, not a change. */
export const BACK_MS = 1_500;

const onScreen = new Map<string, number>();
let last: TerminalKind | null = null;
let backAt = -Infinity;

function onTheme(): void {
  const now = settingKind();
  if (now === last) return;
  last = now;
  if (document.visibilityState === "hidden" || Date.now() - backAt < BACK_MS) return;
  for (const id of onScreen.keys()) {
    const told = toldLook(id);
    if (told !== null && told.follows && told.look !== now && !isKindChosen(id)) void tell(id, now);
  }
}

function onVisible(): void {
  if (document.visibilityState !== "hidden") backAt = Date.now();
}

/** `termId` is on screen until the returned function runs. */
export function showsTerminal(termId: string): () => void {
  if (last === null) {
    // From here on for the life of the page, also with no terminal on screen: a change that happened in between is
    // not one that the next terminal sees.
    last = settingKind();
    window.addEventListener(THEME_APPLIED_EVENT, onTheme);
    document.addEventListener("visibilitychange", onVisible);
  }
  onScreen.set(termId, (onScreen.get(termId) ?? 0) + 1);
  return () => {
    const n = (onScreen.get(termId) ?? 1) - 1;
    if (n > 0) onScreen.set(termId, n);
    else onScreen.delete(termId);
  };
}

/** Test seam. */
export function resetLiveLookForTest(): void {
  window.removeEventListener(THEME_APPLIED_EVENT, onTheme);
  document.removeEventListener("visibilitychange", onVisible);
  onScreen.clear();
  telling.clear();
  last = null;
  backAt = -Infinity;
}
