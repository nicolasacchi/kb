// CONVPAGE — the held turns of the Conversation rail. `useConversation` stays
// the sole owner of the NEWEST window and its SSE invalidation (#23, sessions
// pattern, no new stream, no polling); the older pages loaded here are plain
// component state, validated against every new newest window, never written to
// the TanStack cache and never persisted. Terminal bytes never come near it.

import { useCallback, useEffect, useLayoutEffect, useRef, useState } from "react";
import { flushSync } from "react-dom";
import { useQueryClient } from "@tanstack/react-query";
import type { ConvRow } from "../../api/generated/ConvRow";
import { fetchConversationPage, type ConversationResult } from "../../api/sessions";
import { conversationKey } from "../../hooks/useConversation";
import { groupedNumber } from "../../lib/numberText";
import {
  LOAD_ALL_CAP,
  TOO_MANY_MESSAGE,
  loadHead,
  loadOlder,
  mergeNewest,
  mergeOlder,
  type FetchPage,
  type HeldState,
} from "./convPages";

export type PagingBusy = "earlier" | "all" | "first" | null;

export interface ConvPaging {
  rows: ConvRow[];
  /** M: `total` of the newest window. */
  total: number;
  /** N: distinct held ids. */
  loaded: number;
  allHeld: boolean;
  /** Older rows were dropped because the session changed under them. */
  reset: boolean;
  busy: PagingBusy;
  progress: { loaded: number; total: number } | null;
  /** The last honest status (cap reached, refusal, changed, error), or null. */
  message: string | null;
  /** What was asked for when `message` came: it is said beside that control. */
  messageOf: PagingBusy;
  loadEarlier: () => void;
  loadAll: () => void;
  /** Resolves true when the session's first row is held (scroll to it), false when refused/failed. */
  jumpFirst: () => Promise<boolean>;
  cancel: () => void;
}

interface Ui {
  busy: PagingBusy;
  progress: { loaded: number; total: number } | null;
  message: string | null;
  messageOf: PagingBusy;
}
const IDLE: Ui = { busy: null, progress: null, message: null, messageOf: null };

export const CHANGED_MESSAGE = "The session changed while loading; try again.";
export const FAILED_MESSAGE = "Could not load earlier turns.";
export const NONE_OLDER_MESSAGE = "No earlier turns could be found.";
export const CAP_MESSAGE_PREFIX = `Stopped at the ${groupedNumber(LOAD_ALL_CAP)}-turn limit`;
export const capMessage = (loaded: number, total: number): string =>
  `${CAP_MESSAGE_PREFIX}: ${loaded.toLocaleString("en-US")} of ${total.toLocaleString("en-US")} turns loaded.`;

type StepResult = "ok" | "empty" | "changed" | "error" | "aborted";

function messageFor(r: StepResult): string | null {
  if (r === "changed") return CHANGED_MESSAGE;
  if (r === "error") return FAILED_MESSAGE;
  if (r === "empty") return NONE_OLDER_MESSAGE;
  return null;
}

export function useConvPaging(sid: string | undefined, newest: ConversationResult | undefined): ConvPaging {
  const qc = useQueryClient();
  const win = newest?.kind === "ok" ? newest.conversation : null;
  const [state, setState] = useState<{ sid: string | undefined; held: HeldState | null }>({ sid, held: null });
  const [ui, setUi] = useState<Ui>(IDLE);
  const heldRef = useRef<HeldState | null>(null);
  const opRef = useRef<AbortController | null>(null);

  const abortOp = useCallback((): void => {
    opRef.current?.abort();
    opRef.current = null;
  }, []);

  // A different session: everything held belongs to the old one.
  useLayoutEffect(() => {
    abortOp();
    heldRef.current = null;
    setState({ sid, held: null });
    setUi(IDLE);
  }, [sid, abortOp]);

  // A new newest window: union it onto the held rows or drop the older ones.
  useLayoutEffect(() => {
    if (!win) return;
    const prev = heldRef.current;
    const next = mergeNewest(prev, { rows: win.rows, total: win.total, gen: win.capture_gen });
    if (prev && next.reset && !prev.reset) {
      abortOp();
      setUi(IDLE);
    }
    heldRef.current = next;
    setState({ sid, held: next });
  }, [win, sid, abortOp]);

  useEffect(() => abortOp, [abortOp]);

  const fetchPage = useCallback<FetchPage>(
    async (from, limit, signal) => {
      const r = await fetchConversationPage(sid as string, { from, limit, signal });
      if (r.kind !== "ok") return null;
      const c = r.conversation;
      return { rows: c.rows, next_cursor: c.next_cursor, total: c.total, capture_gen: c.capture_gen };
    },
    [sid],
  );

  // Commit older rows in front of what is held; discard if the front moved.
  const commitOlder = useCallback(
    (older: ConvRow[], base: HeldState): boolean => {
      const cur = heldRef.current;
      if (!cur || cur.rows.length === 0 || cur.rows[0].id !== base.rows[0].id) return false;
      const next: HeldState = { ...cur, rows: mergeOlder(cur.rows, older), reset: false };
      heldRef.current = next;
      flushSync(() => setState({ sid, held: next }));
      return true;
    },
    [sid],
  );

  const step = useCallback(
    async (ctrl: AbortController, mode: "older" | "head"): Promise<StepResult> => {
      const base = heldRef.current;
      if (!base || base.rows.length === 0) return "empty";
      let res;
      try {
        const chain = mode === "older" ? loadOlder : loadHead;
        res = await chain(base.rows, fetchPage, { signal: ctrl.signal, expectGen: base.gen });
      } catch {
        return ctrl.signal.aborted ? "aborted" : "error";
      }
      if (ctrl.signal.aborted) return "aborted";
      if (res.kind === "changed") {
        void qc.invalidateQueries({ queryKey: conversationKey(sid) });
        return "changed";
      }
      if (res.kind === "empty") return "empty";
      return commitOlder(res.rows, base) ? "ok" : "aborted";
    },
    [fetchPage, commitOlder, qc, sid],
  );

  const begin = useCallback(
    (busy: Exclude<PagingBusy, null>, run: (ctrl: AbortController) => Promise<Ui["message"]>): Promise<void> | null => {
      if (opRef.current || !sid) return null;
      const ctrl = new AbortController();
      opRef.current = ctrl;
      const h = heldRef.current;
      setUi({ busy, progress: h ? { loaded: h.rows.length, total: h.total } : null, message: null, messageOf: null });
      return run(ctrl).then(
        (message) => {
          if (opRef.current !== ctrl) return;
          opRef.current = null;
          setUi({ busy: null, progress: null, message, messageOf: busy });
        },
        () => {
          if (opRef.current !== ctrl) return;
          opRef.current = null;
          setUi({ busy: null, progress: null, message: FAILED_MESSAGE, messageOf: busy });
        },
      );
    },
    [sid],
  );

  const loadEarlier = useCallback((): void => {
    void begin("earlier", async (ctrl) => messageFor(await step(ctrl, "older")));
  }, [begin, step]);

  const loadAll = useCallback((): void => {
    void begin("all", async (ctrl) => {
      for (;;) {
        const h = heldRef.current;
        if (!h || h.rows.length >= h.total) return null;
        if (h.rows.length >= LOAD_ALL_CAP) return capMessage(h.rows.length, h.total);
        const r = await step(ctrl, "older");
        if (r === "aborted") return null;
        if (r !== "ok") return messageFor(r);
        const after = heldRef.current;
        if (opRef.current === ctrl && after) setUi((u) => ({ ...u, progress: { loaded: after.rows.length, total: after.total } }));
      }
    });
  }, [begin, step]);

  const jumpFirst = useCallback(async (): Promise<boolean> => {
    const h = heldRef.current;
    if (!h) return false;
    if (h.rows.length >= h.total) return true;
    if (h.total > LOAD_ALL_CAP) {
      setUi((u) => ({ ...u, message: TOO_MANY_MESSAGE(h.total), messageOf: "first" }));
      return false;
    }
    const out = { r: "aborted" as StepResult };
    const done = begin("first", async (ctrl) => {
      out.r = await step(ctrl, "head");
      return messageFor(out.r);
    });
    if (done === null) return false;
    await done;
    return out.r === "ok";
  }, [begin, step]);

  const cancel = useCallback((): void => {
    abortOp();
    setUi(IDLE);
  }, [abortOp]);

  const held = state.sid === sid ? state.held : null;
  const rows = held ? held.rows : (win?.rows ?? []);
  const total = held ? held.total : (win?.total ?? 0);
  return {
    rows,
    total,
    loaded: rows.length,
    allHeld: rows.length >= total,
    reset: held?.reset ?? false,
    busy: ui.busy,
    progress: ui.progress,
    message: ui.message,
    messageOf: ui.messageOf,
    loadEarlier,
    loadAll,
    jumpFirst,
    cancel,
  };
}
