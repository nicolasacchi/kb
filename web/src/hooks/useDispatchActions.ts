// DISP14 — in-flight and refusal bookkeeping for the board's operator buttons.
// A button disables while its request runs and shows the server's refusal; it
// never marks anything done itself (the `dispatch.updated` SSE re-reads, #23).
// DISPSTALE: it also re-reads the board once its own POST settles, so the
// operator's tap never depends on a live stream to leave Needs-you.
// ASKPAGE: an accepted answer to a session's permission takes the question off
// the page's live rows at once (`lib/answeredHere.ts`), so no bar or list goes
// on asking for it.

import { useCallback, useRef, useState } from "react";
import { CHANGED_COPY, DispatchApiError, questionChanged, type DispatchAct, type DispatchList, type DispatchRead } from "../api/dispatch";
import { queryClient } from "../api/queryClient";
import type { LiveStatusRow } from "../api/sessions";
import { markAnswered } from "../lib/answeredHere";
import { LIVE_SESSIONS_KEY } from "../lib/liveSessionsKey";

export interface DispatchActions {
  /** True while the action `key` is in flight. */
  busy: (key: string) => boolean;
  /** Any action in flight (the global toggles disable while one runs). */
  anyBusy: boolean;
  /** The refusal caption of the last attempt at `key`, or null. */
  error: (key: string) => string | null;
  /** Run `fn` as action `key`: sets busy, clears then records the error. */
  run: (key: string, fn: () => Promise<unknown>) => Promise<void>;
}

/** The caption a refusal gets: the server's reason, with the tier-off 404 spelled out. */
export function refusalCaption(e: unknown): string {
  if (e instanceof DispatchApiError) {
    if (e.status === 404 && e.code === null) {
      return "Operator actions need both [dispatch] and [terminal] enabled on the daemon.";
    }
    if (e.status === 403) return `Refused by the terminal gate: ${e.message}`;
    return questionChanged(e) ? CHANGED_COPY : e.message;
  }
  return e instanceof Error ? e.message : String(e);
}

/** The act `id` in what the board has read, whichever of its lists holds it. */
function knownAct(id: string): DispatchAct | undefined {
  for (const list of ["pending", "list", "open"]) {
    const read = queryClient.getQueryData<DispatchRead<DispatchList>>(["dispatch", list]);
    const act = read?.kind === "ok" ? read.data.items.find((a) => a.id === id) : undefined;
    if (act !== undefined) return act;
  }
  return undefined;
}

/**
 * The live row whose question the action `key` answers: `perm:<act>` decides a permission request, `keys:<session>`
 * types the answer into its terminal. Undefined for any other action, and when the session asks something else.
 */
function answeredRow(key: string): LiveStatusRow | undefined {
  const [kind, id] = [key.slice(0, key.indexOf(":")), key.slice(key.indexOf(":") + 1)];
  if (kind !== "perm" && kind !== "keys") return undefined;
  const act = kind === "perm" ? knownAct(id) : undefined;
  const sid = kind === "perm" ? act?.to?.session_id : id;
  const row = queryClient.getQueryData<LiveStatusRow[]>(LIVE_SESSIONS_KEY)?.find((r) => r.session_id === sid);
  if (row?.blocked !== true) return undefined;
  // omp asks for a plan review under a tool name of its own.
  if (row.request?.kind === "plan" && act?.answers?.tool === "plan_review") return row;
  if (row.request !== undefined && row.request.kind !== "permission") return undefined;
  const tool = (row.request?.tool ?? row.blocked_tool)?.toLowerCase();
  const answered = act?.answers?.tool.toLowerCase();
  return tool === undefined || answered === undefined || tool === answered ? row : undefined;
}

export function useDispatchActions(): DispatchActions {
  const [busyKeys, setBusyKeys] = useState<ReadonlySet<string>>(new Set());
  const [errors, setErrors] = useState<ReadonlyMap<string, string>>(new Map());
  const inFlight = useRef(new Set<string>());

  const run = useCallback(async (key: string, fn: () => Promise<unknown>) => {
    if (inFlight.current.has(key)) return;
    inFlight.current.add(key);
    setBusyKeys(new Set(inFlight.current));
    setErrors((m) => {
      if (!m.has(key)) return m;
      const next = new Map(m);
      next.delete(key);
      return next;
    });
    // What it answers is what is asked now, not what may be asked when it returns.
    const row = answeredRow(key);
    try {
      await fn();
      if (row !== undefined) markAnswered(queryClient, row);
    } catch (e) {
      setErrors((m) => new Map(m).set(key, refusalCaption(e)));
    } finally {
      inFlight.current.delete(key);
      setBusyKeys(new Set(inFlight.current));
      // A refused POST (409 stale-block / not-pending) means the card is
      // already stale, so a failure re-reads too.
      void queryClient.invalidateQueries({ queryKey: ["dispatch"] });
      void queryClient.invalidateQueries({ queryKey: ["sessions", "card"] });
    }
  }, []);

  return {
    busy: (key) => busyKeys.has(key),
    anyBusy: busyKeys.size > 0,
    error: (key) => errors.get(key) ?? null,
    run,
  };
}
