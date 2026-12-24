// BPH-S3 — which out-of-memory-killed terminals the operator has already seen, so the tab bar's mark
// (the only attention mark of this feature; a pause is calm and carries none) clears once the hub shows
// them. Browser-local and best effort: storage may be unavailable, the mark then simply stays until the
// row is resumed or removed. Nothing here is server state.

import { useContext, useMemo, useSyncExternalStore } from "react";
import { QueryClient, QueryClientContext, useQuery } from "@tanstack/react-query";
import { useIdentity } from "../../hooks/useArtifactHost";
import { termsQueryOptions } from "../useTerms";
import { unseenKilled } from "./pauseModel";

export const KILLED_SEEN_KEY = "kb-term-oom-seen";
const CAP = 200;
const listeners = new Set<() => void>();
let cache: { raw: string | null; set: ReadonlySet<string> } = { raw: null, set: new Set() };

function readRaw(): string | null {
  try {
    return window.localStorage.getItem(KILLED_SEEN_KEY);
  } catch {
    return null;
  }
}

/** The seen ids (a snapshot that is referentially stable until storage changes). */
export function loadKilledSeen(): ReadonlySet<string> {
  const raw = readRaw();
  if (raw === cache.raw) return cache.set;
  let ids: string[] = [];
  try {
    const v: unknown = raw === null ? [] : JSON.parse(raw);
    if (Array.isArray(v)) ids = v.filter((x): x is string => typeof x === "string");
  } catch {
    ids = [];
  }
  cache = { raw, set: new Set(ids) };
  return cache.set;
}

/** Record ids as seen (newest kept when over the cap). */
export function markKilledSeen(ids: readonly string[]): void {
  if (ids.length === 0) return;
  const cur = loadKilledSeen();
  if (ids.every((i) => cur.has(i))) return;
  const next = [...cur, ...ids.filter((i) => !cur.has(i))].slice(-CAP);
  try {
    window.localStorage.setItem(KILLED_SEEN_KEY, JSON.stringify(next));
  } catch {
    // storage unavailable: the mark just stays
  }
  cache = { raw: null, set: new Set(next) };
  listeners.forEach((l) => l());
}

function subscribe(l: () => void): () => void {
  listeners.add(l);
  const onStorage = (e: StorageEvent): void => {
    if (e.key === null || e.key === KILLED_SEEN_KEY) l();
  };
  window.addEventListener("storage", onStorage);
  return () => {
    listeners.delete(l);
    window.removeEventListener("storage", onStorage);
  };
}

// A nav surface may render without a QueryClientProvider (a unit mount); hooks cannot be conditional, so
// with no provider the query is DISABLED and runs against this private client, which never fetches.
const FALLBACK_CLIENT = new QueryClient();
const EMPTY: ReadonlySet<string> = new Set<string>();

/** How many killed rows the operator has not seen yet. Reads the shared `["terms"]` cache; never fetches for a non-admitted caller. */
export function useUnseenKilledCount(): number {
  const admitted = useIdentity()?.terminal_admitted === true;
  const provided = useContext(QueryClientContext);
  const q = useQuery({ ...termsQueryOptions, enabled: admitted && provided !== undefined }, provided ?? FALLBACK_CLIENT);
  const seen = useSyncExternalStore(subscribe, loadKilledSeen, () => EMPTY);
  const rows = q.data;
  return useMemo(() => (admitted ? unseenKilled(rows, seen).length : 0), [admitted, rows, seen]);
}
