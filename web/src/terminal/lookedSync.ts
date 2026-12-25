// The marks of `looked.ts`, the same on every device: the client of `/api/term-looked` (server side:
// crates/kb-server/src/terminal/looked.rs) and what keeps the two in step.
//
// The daemon's list is read when the first mark is needed, and again when `term.looked` says it changed. What is
// written here goes out a moment later, or at once when the page is left. A mark that could not be sent stays
// unsent in this browser until the next one is written or the next page opens. A daemon that does not keep marks
// answers 404: then each browser has its own.

import type { QueryClient } from "@tanstack/react-query";
import { currentDaemonBase } from "../api/base";
import type { TermLook } from "../api/generated/TermLook";
import type { TermLookedList } from "../api/generated/TermLookedList";
import type { TermLookedWrite } from "../api/generated/TermLookedWrite";
import { TERMINAL_INTENT_HEADER, TERMINAL_INTENT_VALUE, TermsApiError, termsError } from "../api/terms";
import { isTurnId } from "./rail/convBookmarks";
import { adoptMarks, onMarkWritten, outbox, type Outbox } from "./looked";
import type { LookedMark } from "./visit";

/** The query key; the `term.looked` SSE event invalidates it. */
export const TERM_LOOKED_KEY = ["term", "looked"] as const;

/** A mark is written when a look ends and another one begins: both go out together. */
export const SEND_AFTER_MS = 1_500;
/** So many at a time: a request may have 16 KiB. */
export const BATCH = 50;

const url = (): string => `${currentDaemonBase()}/api/term-looked`;
const headers = { Accept: "application/json", [TERMINAL_INTENT_HEADER]: TERMINAL_INTENT_VALUE };

async function answer(res: Response): Promise<TermLookedList> {
  if (!res.ok) throw await termsError(res);
  const list = (await res.json().catch(() => null)) as TermLookedList | null;
  if (list === null || !Array.isArray(list.looks) || typeof list.rev !== "number") {
    throw new TermsApiError(502, null, "bad reply to what was looked at");
  }
  return list;
}

export async function fetchLooked(signal?: AbortSignal): Promise<TermLookedList> {
  return answer(await fetch(url(), { headers, signal }));
}

export function marksOf(list: TermLookedList): Map<string, LookedMark> {
  return new Map(list.looks.map((l) => [l.session, { at: l.at, turn: isTurnId(l.turn) ? l.turn : null }]));
}

const lookOf = (session: string, mark: LookedMark): TermLook => ({ session, at: mark.at, turn: mark.turn });

async function post(box: Outbox, leaving: boolean): Promise<TermLookedList> {
  const body: TermLookedWrite = {
    looks: box.marks.map(([sid, mark]) => lookOf(sid, mark)),
    undo: box.undone.map(({ sid, at, was }) => ({ session: sid, at, was: was === null ? null : lookOf(sid, was) })),
  };
  return answer(
    await fetch(url(), {
      method: "POST",
      headers: { ...headers, "Content-Type": "application/json" },
      body: JSON.stringify(body),
      // The page may be gone before the answer is there.
      keepalive: leaving,
    }),
  );
}

/** Send what is written from now on, and what is unsent. Returns what ends that. */
export function keepSending(qc: QueryClient): () => void {
  let timer: number | undefined;
  let sending = false;
  let over = false;

  const later = (): void => {
    if (timer === undefined && !over) timer = window.setTimeout(() => void send(false), SEND_AFTER_MS);
  };
  const send = async (leaving: boolean): Promise<void> => {
    window.clearTimeout(timer);
    timer = undefined;
    if (sending) return;
    const all = outbox();
    // The newest first: they are what the other device asks about.
    const box: Outbox = { marks: all.marks.slice(-BATCH), undone: all.undone.slice(0, BATCH) };
    if (box.marks.length === 0 && box.undone.length === 0) return;
    sending = true;
    let sent = false;
    try {
      const list = await post(box, leaving);
      // A read that began before this write would bring the older list back.
      await qc.cancelQueries({ queryKey: TERM_LOOKED_KEY });
      adoptMarks(marksOf(list), box);
      qc.setQueryData(TERM_LOOKED_KEY, list);
      sent = true;
    } catch {
      // Still unsent: the next mark or the next page tries again.
    }
    sending = false;
    const rest = outbox();
    if (sent && rest.marks.length + rest.undone.length > 0) later();
  };
  const hidden = (): boolean => document.visibilityState === "hidden";
  // On the window, so after every terminal of the page has written the end of its look.
  const onHide = (): void => {
    if (hidden()) void send(true);
  };

  onMarkWritten(() => (hidden() ? void send(true) : later()));
  window.addEventListener("visibilitychange", onHide);
  later();
  return () => {
    over = true;
    window.clearTimeout(timer);
    onMarkWritten(null);
    window.removeEventListener("visibilitychange", onHide);
  };
}
