// Send when done: a message the operator wrote and marked goes into its terminal by itself, once, when the agent's
// turn has ended. The daemon keeps it and sends it (`terminal/when_done.rs`), so it goes with every page closed.
// Here is what the pages need for that: whether the choice is offered, what cannot wait, and what became of it, in
// words.
//
//   * The marks are read by nobody who has none: a terminal's row in the list counts them, and the read starts with
//     that count.
//   * Nothing here sends a text again. What may have been sent is the operator's to decide.

import { useCallback, useMemo } from "react";
import { useQuery, useQueryClient, type QueryClient } from "@tanstack/react-query";
import type { LiveStatusRow } from "../../api/generated/LiveStatusRow";
import type { WhenDone } from "../../api/generated/WhenDone";
import type { WhenDoneWhy } from "../../api/generated/WhenDoneWhy";
import { folderProject } from "../binding";
import { isPlainCommand } from "../harnessCaps";
import {
  PromptsApiError,
  WHEN_DONE_KEY,
  armPrompt,
  fetchMarked,
  fetchPrompts,
  patchPrompt,
  sendMarkedNow,
  termPromptsKey,
  type MarkedPrompt,
  type MarkedPrompts,
  type PromptList,
  type PromptPatch,
} from "./promptsApi";
import { MAX_PROMPT_BYTES, byteLength } from "./promptsModel";

export const WHEN_DONE_LABEL = "Send when done";
export const WHEN_DONE_TITLE = "Send when done: it waits here and goes by itself when the agent has finished";

/** The agent is in a turn, also when it asks something in the middle of one. When it is free, Send does the same. */
export function inTurn(live: Pick<LiveStatusRow, "state"> | null | undefined): boolean {
  return live?.state === "working" || live?.state === "stalled";
}

/** Why `text` cannot go with nobody at the screen, or null when it can. */
export function cannotWait(harness: string, text: string, bracketPaste: boolean | null): string | null {
  const body = text.trim();
  if (byteLength(body) > MAX_PROMPT_BYTES) return "Too long to wait: a message that waits has 8192 bytes at most.";
  if (body.startsWith("@")) return "A text that starts with @ opens the list of files. Put a word before it.";
  if (body.startsWith("/") && !isPlainCommand(harness, body)) {
    return `${body.split(/\s/, 1)[0]} may open a menu that waits for a choice. Send it yourself when the agent is done.`;
  }
  if (bracketPaste === false && /[\r\n]/.test(body)) return "This terminal takes one line at a time. Write it as one line.";
  return null;
}

const WAITS: Readonly<Partial<Record<WhenDoneWhy, string>>> = {
  asks: "Waits: the agent asks something.",
  "just-typed": "Waits: somebody just typed in the terminal.",
  unsent: "Waits: somebody typed in the terminal and pressed no Enter since.",
  "other-text": "Waits: a message from another agent is in the input line.",
  helpers: "Waits: the agent has finished, but its helpers still work.",
  unlinked: "Waits: no session is linked to the terminal now.",
  "no-turn-yet": "Waits: kb has not seen the agent finish a turn yet.",
  unreachable: "Waits: the terminal does not answer.",
  earlier: "Waits until you have looked at the message before it.",
  stopped: "Waits: the turn failed. It goes after one that ends well.",
  "you-stopped": "Waits: you stopped the agent. It goes after its next turn.",
};

const NOT_SENT: Readonly<Partial<Record<WhenDoneWhy, string>>> = {
  closed: "Not sent: the terminal was closed.",
  restarted: "Not sent: the machine restarted or you logged out.",
  paused: "Not sent: the terminal was paused.",
  "other-session": "Not sent: another session is in the terminal.",
  "session-ended": "Not sent: the session ended.",
  "too-old": "Not sent: it waited for 24 hours.",
  refused: "Not sent: the terminal did not take the text.",
};

/** Where a marked message stands, in a sentence. */
export function whenDoneNote(mark: WhenDone): string {
  const why = mark.why;
  switch (mark.state) {
    case "armed":
      return (why !== undefined ? WAITS[why] : undefined) ?? "Goes when the agent is done.";
    case "sending":
      return "Being sent now.";
    case "unsure":
      return "May have been sent. Look in the terminal.";
    case "written":
      return "Written in the input line of the terminal, but not sent.";
    case "ended":
      return (why !== undefined ? NOT_SENT[why] : undefined) ?? "Not sent.";
  }
}

/** It did not go and will not: the operator has to look at it. */
export function needsLook(m: MarkedPrompt): boolean {
  const state = m.item.when_done?.state;
  return state === "unsure" || state === "written" || state === "ended";
}

/** Put an answered queue into the cache, for the queue and for the marked messages alike. */
export function tookList(qc: QueryClient, project: string, list: PromptList): void {
  qc.setQueryData(termPromptsKey(project), list);
  const mine = list.items.filter((i) => i.when_done !== undefined).map((item): MarkedPrompt => ({ project, rev: list.rev, item }));
  const all = qc.getQueryData<MarkedPrompts>(WHEN_DONE_KEY);
  if (all === undefined && mine.length === 0) return;
  qc.setQueryData<MarkedPrompts>(WHEN_DONE_KEY, { items: [...(all?.items ?? []).filter((m) => m.project !== project), ...mine] });
  // The other projects' marks were never read: whoever shows them reads them now.
  if (all === undefined) void qc.invalidateQueries({ queryKey: WHEN_DONE_KEY });
}

const NONE: readonly MarkedPrompt[] = [];

/**
 * The marked messages of every project, in the order they go. `on`: there are some; until then, and once none is
 * left, nothing is read.
 */
export function useMarked(on: boolean): readonly MarkedPrompt[] {
  const { data } = useQuery({
    queryKey: WHEN_DONE_KEY,
    queryFn: ({ signal }) => fetchMarked(signal),
    enabled: (query) => on || (query.state.data?.items.length ?? 0) > 0,
    staleTime: Infinity,
  });
  return useMemo(
    () => (data === undefined ? NONE : [...data.items].sort((a, b) => (a.item.when_done?.armed_at ?? 0) - (b.item.when_done?.armed_at ?? 0))),
    [data],
  );
}

function wordsOf(e: unknown): string {
  return e instanceof Error && e.message !== "" ? e.message : "The daemon did not answer";
}

/**
 * Keeps a message for a terminal until its agent is done: resolves to null once the daemon has it, else to why it
 * has not. Undefined while there is nothing to wait for, or no project to keep it under.
 */
export function useHoldUntilDone(at: {
  termId: string;
  harness: string;
  cwd: string | null | undefined;
  /** The project the server names by that cwd (`project_slug` of the row). */
  project: string | undefined;
  live: Pick<LiveStatusRow, "state"> | null | undefined;
  bracketPaste: boolean | null;
}): ((text: string) => Promise<string | null>) | undefined {
  const { termId, harness, bracketPaste } = at;
  const qc = useQueryClient();
  const project = folderProject(at);
  const hold = useCallback(
    async (text: string): Promise<string | null> => {
      if (project === null) return "No project folder is known for this terminal.";
      const why = cannotWait(harness, text, bracketPaste);
      if (why !== null) return why;
      try {
        tookList(qc, project, await armPrompt(project, text.trim(), termId));
        return null;
      } catch (e) {
        return wordsOf(e);
      }
    },
    [qc, project, termId, harness, bracketPaste],
  );
  return project !== null && inTurn(at.live) ? hold : undefined;
}

/** What the operator decides about a marked message. `sent`: it was sent. `keep`: take the mark off, the text stays. */
export type WhenDoneAct = "now" | "sent" | "keep";

/** One change; when the queue moved on meanwhile it is tried once more, if the message still stands where it stood. */
async function change(m: MarkedPrompt, patch: PromptPatch): Promise<PromptList> {
  const { project, item, rev } = m;
  try {
    return await patchPrompt(project, item.id, patch, rev);
  } catch (e) {
    if (!(e instanceof PromptsApiError) || !e.stale) throw e;
  }
  const fresh = await fetchPrompts(project);
  const now = fresh.items.find((i) => i.id === item.id);
  if (now === undefined || now.when_done?.state !== item.when_done?.state) return fresh;
  return patchPrompt(project, item.id, patch, fresh.rev);
}

/** Do `act`; resolves to null, or to why it was not done. */
export function useWhenDoneAct(): (m: MarkedPrompt, act: WhenDoneAct) => Promise<string | null> {
  const qc = useQueryClient();
  return useCallback(
    async (m, act) => {
      try {
        const list = act === "now" ? await sendMarkedNow(m.project, m.item.id) : await change(m, act === "sent" ? { done: true } : { disarm: true });
        tookList(qc, m.project, list);
        return null;
      } catch (e) {
        return wordsOf(e);
      }
    },
    [qc],
  );
}
