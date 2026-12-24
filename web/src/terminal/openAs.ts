// "Open agents as": what the page of an agent's terminal shows first in this browser, the terminal (the
// default) or its conversation alone. A conversation alone has no terminal behind it: no connection, no
// ticket, no history, until the reader asks for the terminal (`convfirst/useOpenView.ts`).
//
// The setting is browser-local, a live store like `commands/palette/paletteChord.ts`. One terminal can be
// opened the other way; that choice lives as long as the page and ends when the setting is changed.
//
// Pure of xterm: the pool asks `opensAsConversation` before it gets a ticket ready for a terminal that is
// about to open.

import { useSyncExternalStore } from "react";
import type { TermRow } from "../api/terms";
import { findOffered } from "./findOffer";
import { harnessCaps } from "./harnessCaps";

export type OpenAs = "terminal" | "conversation";

export const OPEN_AS_KEY = "kb.term.openAs";
export const DEFAULT_OPEN_AS: OpenAs = "terminal";

export function isOpenAs(v: unknown): v is OpenAs {
  return v === "terminal" || v === "conversation";
}

function storage(): Storage | null {
  try {
    return typeof window === "undefined" ? null : window.localStorage;
  } catch {
    return null;
  }
}

function readStored(): OpenAs {
  try {
    const raw = storage()?.getItem(OPEN_AS_KEY) ?? null;
    return isOpenAs(raw) ? raw : DEFAULT_OPEN_AS;
  } catch {
    return DEFAULT_OPEN_AS;
  }
}

/** Storage did not take the value: the in-memory copy is the only one. */
let memory: OpenAs | null = null;
const subs = new Set<() => void>();

/** What the reader chose for one terminal, against the setting or with it. */
const chosen = new Map<string, OpenAs>();

function notify(): void {
  for (const s of [...subs]) s();
}

function onStorage(e: StorageEvent): void {
  if (e.key !== null && e.key !== OPEN_AS_KEY) return;
  memory = null;
  chosen.clear();
  notify();
}

/** The setting now (non-reactive). */
export function getOpenAs(): OpenAs {
  return memory ?? readStored();
}

/** Change the setting. What was chosen for single terminals ends: this is the later word. */
export function setOpenAs(v: OpenAs): void {
  memory = null;
  chosen.clear();
  try {
    const s = storage();
    if (s === null) memory = v;
    else if (v === DEFAULT_OPEN_AS) s.removeItem(OPEN_AS_KEY);
    else s.setItem(OPEN_AS_KEY, v);
  } catch {
    memory = v;
  }
  notify();
}

function subscribe(cb: () => void): () => void {
  if (subs.size === 0 && typeof window !== "undefined") window.addEventListener("storage", onStorage);
  subs.add(cb);
  return () => {
    subs.delete(cb);
    if (subs.size === 0 && typeof window !== "undefined") window.removeEventListener("storage", onStorage);
  };
}

/** The live setting. */
export function useOpenAs(): OpenAs {
  return useSyncExternalStore(subscribe, getOpenAs, () => DEFAULT_OPEN_AS);
}

/** The reader chose this view for terminal `id`: it opens that way again while the page lives. */
export function chooseView(id: string, view: OpenAs): void {
  chosen.set(id, view);
}

/**
 * The session whose conversation can stand for the terminal: a VERIFIED one (never the guess from the
 * folder) of a harness with a view. Undefined for a shell, an unbound terminal, and one without a view.
 */
export function conversationSession(row: Pick<TermRow, "harness" | "session_id" | "renderer"> | undefined): string | undefined {
  // A row whose harness the runner did not report (a stale one) has no view.
  if (!row?.session_id || row.harness === null || !harnessCaps(row.harness, row.renderer).conversation) return undefined;
  return row.session_id;
}

/** How this terminal opens now. A hit of the search is a place in the terminal's history: it opens that. */
export function viewOf(id: string, row: TermRow | undefined): OpenAs {
  if ((chosen.get(id) ?? getOpenAs()) === "terminal" || findOffered(id)) return "terminal";
  return conversationSession(row) === undefined ? "terminal" : "conversation";
}

let rows: readonly TermRow[] = [];
/** The list as read last, for `opensAsConversation`, whose callers know an id only. */
export function noteTerms(terms: readonly TermRow[]): void {
  rows = terms;
}

/** Terminal `id` opens without its terminal: nothing is to be made ready for it. */
export function opensAsConversation(id: string): boolean {
  return viewOf(id, rows.find((r) => r.id === id)) === "conversation";
}

/** Test seam: forget what is held in memory. */
export function resetOpenAsForTest(): void {
  memory = null;
  chosen.clear();
  rows = [];
}
