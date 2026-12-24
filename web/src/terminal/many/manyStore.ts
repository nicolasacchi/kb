// One message to several terminals: the choice, the text and what came of it.
//
//   * In memory, for this page load: nothing is stored or logged, and the text is in no address.
//   * It outlives the Terminals page. A row is a link: whoever opens a terminal while the message is on its way
//     must find on the way back who took it, or would send it twice.
//   * Each terminal gets the message once. A clear refusal wrote nothing, so that one stays chosen and can be
//     tried again; one without a clear answer leaves the choice, like one that took it.

import { useSyncExternalStore } from "react";
import type { HubRow } from "../hub/termHub";
import { sendText } from "../phone/driveApi";
import { guardCtx } from "../phone/lineFact";
import { HELD_HERE, resultOfError, stopReason, type ManyResult } from "./manyModel";

/** How many terminals are written to at the same time. */
export const AT_ONCE = 3;

export interface ManyState {
  /** The page shows the choice. */
  on: boolean;
  /** The message; it stays when the choice is left. */
  text: string;
  chosen: ReadonlySet<string>;
  /** By terminal id, for the message sent last. */
  results: ReadonlyMap<string, ManyResult>;
  /** That message while not every terminal took it, else null. */
  sentText: string | null;
  sending: boolean;
  /** Why the text goes to nobody; until it changes. */
  stop: string | null;
}

const NEW: ManyState = {
  on: false,
  text: "",
  chosen: new Set(),
  results: new Map(),
  sentText: null,
  sending: false,
  stop: null,
};

let state = NEW;
const readers = new Set<() => void>();

function set(patch: Partial<ManyState>): void {
  state = { ...state, ...patch };
  for (const reader of [...readers]) reader();
}

function subscribe(reader: () => void): () => void {
  readers.add(reader);
  return () => {
    readers.delete(reader);
  };
}

/** `pick` must answer the same value while the state is the same (no new object). */
export function useMany<T>(pick: (s: ManyState) => T): T {
  const read = (): T => pick(state);
  return useSyncExternalStore(subscribe, read, read);
}

export function openMany(): void {
  set({ on: true });
}

/** Leave the choice; the text stays. False while a message is on its way: its results would be lost. */
export function leaveMany(): boolean {
  if (state.sending) return false;
  set({ ...NEW, text: state.text });
  return true;
}

export function setManyText(text: string): void {
  if (!state.sending) set({ text, stop: null });
}

export function chooseMany(ids: readonly string[], on: boolean): void {
  if (state.sending) return;
  const chosen = new Set(state.chosen);
  for (const id of ids) {
    if (on) chosen.add(id);
    else chosen.delete(id);
  }
  set({ chosen, stop: null });
}

/** The text in the field is the one some terminal did not take. */
export function sameMessage(s: ManyState): boolean {
  return s.sentText !== null && s.text.trim() === s.sentText;
}

/** This terminal has this message, or may have it: only its own box chooses it again. */
export function hasMessage(result: ManyResult | undefined): boolean {
  return result !== undefined && result.kind !== "refused";
}

async function sendOne(row: HubRow, text: string): Promise<ManyResult> {
  const { id, harness } = row.term;
  if (guardCtx(id).lineNonEmpty) return HELD_HERE;
  try {
    // Nothing that needs a confirmation gets here (`stopReason`).
    const drive = { termId: id, harness, viewer: null, confirm: async () => false };
    const r = await sendText(drive, text, { enter: true, ifFree: true });
    if (r.kind === "sent") return { kind: "sent" };
    if (r.kind === "declined") return { kind: "refused", why: "It needs a confirmation in the terminal." };
    return { kind: r.conflict ? "written" : "unknown" };
  } catch (e) {
    return resultOfError(e);
  }
}

/** Send the text to `targets`, each once. Never rejects. */
export async function sendMany(targets: readonly HubRow[]): Promise<void> {
  const text = state.text.trim();
  if (state.sending || text === "" || targets.length === 0) return;
  const stop = stopReason(text, targets.map((r) => r.term.harness));
  if (stop !== null) {
    set({ stop });
    return;
  }
  const results = new Map<string, ManyResult>(sameMessage(state) ? state.results : null);
  for (const r of targets) results.set(r.term.id, { kind: "sending" });
  set({ sending: true, sentText: text, results, stop: null });

  const queue = [...targets];
  const worker = async (): Promise<void> => {
    for (let row = queue.shift(); row !== undefined; row = queue.shift()) {
      const result = await sendOne(row, text);
      set({ results: new Map(state.results).set(row.term.id, result) });
    }
  };
  await Promise.all(Array.from({ length: Math.min(AT_ONCE, targets.length) }, worker));

  const all = [...state.results];
  if (all.every(([, r]) => r.kind === "sent")) {
    // Everybody has it: the next message goes to the same ones, unless the choice is changed.
    set({ sending: false, text: "", sentText: null, chosen: new Set(all.map(([id]) => id)) });
  } else {
    set({ sending: false, chosen: new Set(all.filter(([, r]) => r.kind === "refused").map(([id]) => id)) });
  }
}

export function __resetMany(): void {
  set(NEW);
}
