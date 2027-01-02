// TERMLEFT - the browser-local "the harness input line may be non-empty" fact.
//
// The SPA cannot see the prompt. It knows only what THIS client sent since the
// last submit, so the fact is a convention, not a measurement: text typed from
// another client, or removed with Backspace, is not known. The Claude `Left`
// guard (guards.ts) uses it to ask only when the line may be empty.
//
// Per-terminal, in memory (a reload resets it). The "do not ask again" flag is
// the one persisted bit: localStorage `kb.term.leftok.<termId>`, dropped when
// the terminal is no longer in the terminal list (`pruneLeftSuppressed`).
// Browser-local hub/rail-class state: no TanStack, no SSE.

import { dismissJustAttached } from "../files/justAttachedStore";
import { lineEmptying } from "../inputLine";

export type LineEvent =
  | { kind: "text" | "paste" | "composer-send-no-enter" | "upload-path" | "typed" }
  | { kind: "submit" | "ctrl-c" | "ctrl-u" | "esc" | "backspace" };

/** The next fact after `ev`: text-like events set it, submit/Ctrl-C/Ctrl-U/Esc clear it, Backspace leaves it. */
export function reduceLineFact(fact: boolean, ev: LineEvent): boolean {
  switch (ev.kind) {
    case "text":
    case "paste":
    case "composer-send-no-enter":
    case "upload-path":
    case "typed":
      return true;
    case "submit":
    case "ctrl-c":
    case "ctrl-u":
    case "esc":
      return false;
    case "backspace":
      return fact;
  }
}

const facts = new Map<string, boolean>();
/** Per terminal, the typing field that is told when something goes in beside it (`directLine.ts`). */
const beside = new Map<string, () => void>();

export const lineFact = {
  get: (termId: string): boolean => facts.get(termId) === true,
  set: (termId: string, v: boolean): void => {
    if (v) facts.set(termId, true);
    else facts.delete(termId);
  },
  clear: (termId: string): void => {
    facts.delete(termId);
  },
  /** Ask to be told of every `moved`. The last one that asks is the one on the screen. */
  tell: (termId: string, fn: () => void): void => {
    beside.set(termId, fn);
  },
  /** Text or a key goes to the terminal beside the typing field: said before it is sent, as what is typed after it waits behind it. */
  moved: (termId: string): void => {
    beside.get(termId)?.();
  },
  /** Apply one event to a terminal's fact. */
  feed: (termId: string, ev: LineEvent): void => {
    lineFact.set(termId, reduceLineFact(lineFact.get(termId), ev));
    // The message went, and the picture with it.
    if (ev.kind === "submit") dismissJustAttached(termId);
  },
};

const LEFTOK_PREFIX = "kb.term.leftok.";

export function isLeftSuppressed(termId: string): boolean {
  try {
    return localStorage.getItem(`${LEFTOK_PREFIX}${termId}`) === "1";
  } catch {
    return false;
  }
}

export function setLeftSuppressed(termId: string): void {
  try {
    localStorage.setItem(`${LEFTOK_PREFIX}${termId}`, "1");
  } catch {
    // storage blocked: the guard just keeps asking
  }
}

/** Forget the fact and the suppression of every terminal not in `liveIds` (call after a SUCCESSFUL list load). */
export function pruneLeftSuppressed(liveIds: readonly string[]): void {
  const live = new Set(liveIds);
  for (const id of [...facts.keys()]) if (!live.has(id)) facts.delete(id);
  for (const id of [...beside.keys()]) if (!live.has(id)) beside.delete(id);
  try {
    const drop: string[] = [];
    for (let i = 0; i < localStorage.length; i += 1) {
      const k = localStorage.key(i);
      if (k !== null && k.startsWith(LEFTOK_PREFIX) && !live.has(k.slice(LEFTOK_PREFIX.length))) drop.push(k);
    }
    for (const k of drop) localStorage.removeItem(k);
  } catch {
    // storage blocked: nothing to prune
  }
}

/** The context `needsConfirm` reads for one terminal. An Enter or Ctrl-U counts from the press, not from its arrival. */
export function guardCtx(termId: string): { lineNonEmpty: boolean; leftSuppressed: boolean } {
  return { lineNonEmpty: lineFact.get(termId) && !lineEmptying(termId), leftSuppressed: isLeftSuppressed(termId) };
}

/** What a key sent through the REST key path does to the fact (null: nothing). */
export function keyLineEvent(key: string): LineEvent | null {
  switch (key) {
    case "Enter":
      return { kind: "submit" };
    case "C-c":
      return { kind: "ctrl-c" };
    case "C-u":
      return { kind: "ctrl-u" };
    case "Esc":
      return { kind: "esc" };
    case "Slash":
      return { kind: "typed" };
    default:
      return null;
  }
}
