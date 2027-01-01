// The `["term", "restart"]` query and its presses. The list of terminals says the number of what the last restart
// closed (`restart_rev`); another number, and this is read again. It asks nothing while there is nothing, and by
// itself only every two seconds while terminals are being opened or told to go on.

import { useEffect, useRef, useState, useSyncExternalStore } from "react";
import { useQuery, useQueryClient, type QueryClient } from "@tanstack/react-query";
import type { TermRestart } from "../../api/generated/TermRestart";
import type { TermRestartPress } from "../../api/generated/TermRestartPress";
import type { TermRestartRow } from "../../api/generated/TermRestartRow";
import { getRestartRev, subscribeRestartRev } from "../../api/terms";
import { pageLook } from "../liveLook";
import { fetchRestart, pressRestart, type RestartAct } from "./restartApi";
import { isBeingTold } from "./restartModel";

export const RESTART_KEY = ["term", "restart"] as const;
export const UNDER_WAY_MS = 2_000;

/** See `setRestartRev`: null is nothing to reopen, undefined a daemon that does not know. */
export const useRestartRev = (): number | null | undefined => useSyncExternalStore(subscribeRestartRev, getRestartRev, getRestartRev);

const isUnderWay = (said: TermRestart | null | undefined): boolean =>
  said?.round !== undefined && (said.round.run !== undefined || said.round.rows.some((r) => r.step === "queued" || r.step === "opening" || isBeingTold(r)));

/**
 * What the last restart closed. Undefined: not read yet. Null: it cannot be read, or this daemon does not know it.
 * `always`: also while there is nothing to reopen, for the switch.
 */
export function useRestart({ always = false }: { always?: boolean } = {}): TermRestart | null | undefined {
  const qc = useQueryClient();
  const rev = useRestartRev();
  const has = typeof rev === "number";
  const { data, isError } = useQuery({
    queryKey: RESTART_KEY,
    queryFn: ({ signal }) => fetchRestart(signal),
    enabled: has || always,
    staleTime: Infinity,
    retry: false,
    refetchInterval: (q) => (isUnderWay(q.state.data) ? UNDER_WAY_MS : false),
  });
  useEffect(() => {
    const known = qc.getQueryData<TermRestart | null>(RESTART_KEY);
    if (rev !== undefined && known && known.rev !== rev) void qc.invalidateQueries({ queryKey: RESTART_KEY, exact: true }, { cancelRefetch: false });
  }, [qc, rev]);
  if (!data) return data === undefined && !isError ? undefined : null;
  return has || data.round === undefined ? data : { ...data, round: undefined };
}

/** What a press answered, unless something newer is known already. */
export function keepNewer(qc: QueryClient, said: TermRestart | null): void {
  if (said === null) return;
  qc.setQueryData<TermRestart | null>(RESTART_KEY, (known) => (known && known.rev > said.rev ? known : said));
}

/** The row of one terminal, while there is something to reopen. */
export function useRestartRow(termId: string): TermRestartRow | null {
  const said = useRestart();
  return said?.round?.rows.find((r) => r.id === termId) ?? null;
}

/** The presses. `failure` stands until the next one: nothing here is a message that goes away. */
export function useRestartPress(): { press: (act: RestartAct, ids?: readonly string[]) => Promise<void>; failure: string | null } {
  const qc = useQueryClient();
  const [failure, setFailure] = useState<string | null>(null);
  const pending = useRef(new Set<string>());
  const press = async (act: RestartAct, ids?: readonly string[]): Promise<void> => {
    const key = `${act} ${ids?.join(" ") ?? ""}`;
    if (pending.current.has(key)) return;
    pending.current.add(key);
    setFailure(null);
    const body: TermRestartPress = ids === undefined ? {} : { ids: [...ids] };
    if (act === "reopen") Object.assign(body, pageLook());
    try {
      await qc.cancelQueries({ queryKey: RESTART_KEY, exact: true });
      keepNewer(qc, await pressRestart(act, body));
      void qc.invalidateQueries({ queryKey: ["terms"] }, { cancelRefetch: false });
    } catch (e) {
      setFailure(`This did not work: ${e instanceof Error ? e.message : String(e)}`);
    } finally {
      pending.current.delete(key);
    }
  };
  return { press, failure };
}

/** After a button changed what it does, a press on it does nothing for this long: a double click is one press. */
export const QUIET_MS = 700;

/**
 * Whether a button that does `kind` now takes a press. It is asked at the press. "Reopen" always does: it is what the
 * button did first, and the daemon opens nothing twice.
 */
export function useSettled(kind: string): () => boolean {
  const was = useRef({ kind, at: Number.NEGATIVE_INFINITY });
  if (was.current.kind !== kind) was.current = { kind, at: kind === "reopen" || was.current.kind === "none" ? Number.NEGATIVE_INFINITY : Date.now() };
  return () => Date.now() - was.current.at >= QUIET_MS;
}
