// One message to several terminals: the choice, the text and what came of it. The Terminals page has one of these,
// and so has the page that compares the answers (`compare/`), for asking all again.
//
//   * In memory, for this page load: nothing is logged, and the text is in no address. Only the question that was
//     sent last is kept in this browser, to find its answers by (`compare/lastQuestion.ts`).
//   * It outlives the Terminals page. A row is a link: whoever opens a terminal while the message is on its way
//     must find on the way back who took it, or would send it twice.
//   * Each terminal gets the message once. A clear refusal wrote nothing, so that one stays chosen and can be
//     tried again; one without a clear answer leaves the choice, like one that took it.

import { useSyncExternalStore } from "react";
import { noteQuestion } from "../compare/lastQuestion";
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
  /** When the message of `results` was sent first (epoch ms). */
  sentAt: number;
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
  sentAt: 0,
  sending: false,
  stop: null,
};

/** The text in the field is the one some terminal did not take. */
export function sameMessage(s: ManyState): boolean {
  return s.sentText !== null && s.text.trim() === s.sentText;
}

/** This terminal has this message, or may have it: only its own box chooses it again. */
export function hasMessage(result: ManyResult | undefined): boolean {
  return result !== undefined && result.kind !== "refused";
}

/** The terminals whose agent has the message, or may have it: an answer can come there. */
export function takersOf(results: ReadonlyMap<string, ManyResult>): string[] {
  return [...results].filter(([, r]) => r.kind === "sent" || r.kind === "unknown").map(([id]) => id);
}

/** Send `text` with its Enter into the terminal of `row`, once. Never rejects. */
export async function sendOne(row: HubRow, text: string): Promise<ManyResult> {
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

export interface Many {
  /** `pick` must answer the same value while the state is the same (no new object). */
  use<T>(pick: (s: ManyState) => T): T;
  open(): void;
  /** Leave the choice; the text stays. False while a message is on its way: its results would be lost. */
  leave(): boolean;
  setText(text: string): void;
  choose(ids: readonly string[], on: boolean): void;
  /**
   * Send the text to `targets`, each once. Never rejects. `together`: the terminals whose answers are looked at next
   * to each other afterwards, when that is not simply those that took the message.
   */
  send(targets: readonly HubRow[], together?: readonly string[]): Promise<void>;
  reset(): void;
}

export function createMany(): Many {
  let state = NEW;
  const readers = new Set<() => void>();

  const set = (patch: Partial<ManyState>): void => {
    state = { ...state, ...patch };
    for (const reader of [...readers]) reader();
  };
  const subscribe = (reader: () => void): (() => void) => {
    readers.add(reader);
    return () => {
      readers.delete(reader);
    };
  };

  function useIt<T>(pick: (s: ManyState) => T): T {
    const read = (): T => pick(state);
    return useSyncExternalStore(subscribe, read, read);
  }

  return {
    use: useIt,
    open: () => set({ on: true }),
    leave() {
      if (state.sending) return false;
      set({ ...NEW, text: state.text });
      return true;
    },
    setText(text) {
      if (!state.sending) set({ text, stop: null });
    },
    choose(ids, on) {
      if (state.sending) return;
      const chosen = new Set(state.chosen);
      for (const id of ids) {
        if (on) chosen.add(id);
        else chosen.delete(id);
      }
      set({ chosen, stop: null });
    },
    async send(targets, together) {
      const text = state.text.trim();
      if (state.sending || text === "" || targets.length === 0) return;
      const stop = stopReason(text, targets.map((r) => r.term.harness));
      if (stop !== null) {
        set({ stop });
        return;
      }
      const again = sameMessage(state);
      const results = new Map<string, ManyResult>(again ? state.results : null);
      for (const r of targets) results.set(r.term.id, { kind: "sending" });
      set({ sending: true, sentText: text, sentAt: again ? state.sentAt : Date.now(), results, stop: null });

      const queue = [...targets];
      const worker = async (): Promise<void> => {
        for (let row = queue.shift(); row !== undefined; row = queue.shift()) {
          const result = await sendOne(row, text);
          set({ results: new Map(state.results).set(row.term.id, result) });
        }
      };
      await Promise.all(Array.from({ length: Math.min(AT_ONCE, targets.length) }, worker));

      const all = [...state.results];
      const asked = takersOf(state.results);
      noteQuestion({ text, at: state.sentAt, asked, columns: together ?? asked });
      if (all.every(([, r]) => r.kind === "sent")) {
        // Everybody has it: the next message goes to the same ones, unless the choice is changed.
        set({ sending: false, text: "", sentText: null, chosen: new Set(all.map(([id]) => id)) });
      } else {
        set({ sending: false, chosen: new Set(all.filter(([, r]) => r.kind === "refused").map(([id]) => id)) });
      }
    },
    reset: () => set(NEW),
  };
}

/** The one of the Terminals page. */
const hub = createMany();
export const useMany = hub.use;
export const openMany = hub.open;
export const leaveMany = hub.leave;
export const setManyText = hub.setText;
export const chooseMany = hub.choose;
export const sendMany = hub.send;
export const __resetMany = hub.reset;
