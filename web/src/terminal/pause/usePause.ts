// BPH-S3 — the hooks of "Pause to free memory": the `["term","memory"]` query and the one action set
// (pause, resume, keep, resume all) every surface shares, so there is ONE home for each verb (#30).
//
// Server state is TanStack: `["term","memory"]` is a finite-stale read (no stream of its own; the SSE
// bridge invalidates it on `term.memory` and `term.pause`, #23/#24). Paused rows ride `["terms"]`.
// The browser never marks a row paused or resumed itself: the refetch does. Resume is idempotent and
// guarded per id, so a double tap or two surfaces cannot send it twice.

import { useCallback, useEffect, useRef, useState } from "react";
import { queryOptions, useQuery, useQueryClient, type QueryClient } from "@tanstack/react-query";
import type { TermMemoryView } from "../../api/generated/TermMemoryView";
import { fetchTermMemory, isConfirmWorking, isRunnerTooOld, pauseTerm, ResumeError, resumeTerm, setKeepRunning } from "../../api/pause";
import { TermsApiError, type TermRow } from "../../api/terms";
import { useConfirmOptional } from "../../components/ConfirmProvider";
import { toast } from "../../lib/toast";
import { pauseCopy } from "./pauseCopy";
import { pauseNeedsConfirm } from "./pauseModel";

export const TERM_MEMORY_KEY = ["term", "memory"] as const;

/** How long a memory read stays fresh; the strip adds a slow poll only while it is on screen. */
export const MEMORY_STALE_MS = 30_000;
export const MEMORY_POLL_MS = 30_000;
/** Resume all: one resume at a time, this far apart (design section 9.1). */
export const RESUME_ALL_GAP_MS = 10_000;

export const termMemoryOptions = queryOptions({
  queryKey: TERM_MEMORY_KEY,
  queryFn: ({ signal }) => fetchTermMemory(signal),
  staleTime: MEMORY_STALE_MS,
});

/** The pressure facts; `data` is null when this daemon has no pause feature (older build). */
export function useTermMemory(opts: { enabled?: boolean; poll?: boolean } = {}): {
  mem: TermMemoryView | null;
  isLoading: boolean;
  isError: boolean;
} {
  const q = useQuery({
    ...termMemoryOptions,
    enabled: opts.enabled ?? true,
    ...(opts.poll === true ? { refetchInterval: MEMORY_POLL_MS } : {}),
  });
  return { mem: q.data ?? null, isLoading: q.isPending && (opts.enabled ?? true), isError: q.isError };
}

// One resume per id at a time, whatever surface asked.
const resuming = new Set<string>();

export type ResumeResult = { ok: true; advisory: string | null } | { ok: false; error: ResumeError };

function asResumeError(e: unknown): ResumeError {
  if (e instanceof ResumeError) return e;
  return new ResumeError(0, "other", null, e instanceof Error ? e.message : String(e));
}

/** Idempotent resume of `id`: the SAME id and URL come back live. A second call while one is in flight no-ops. */
export async function runResume(qc: QueryClient, id: string): Promise<ResumeResult | null> {
  if (resuming.has(id)) return null;
  resuming.add(id);
  try {
    const { advisory } = await resumeTerm(id);
    await Promise.all([qc.invalidateQueries({ queryKey: ["terms"] }), qc.invalidateQueries({ queryKey: TERM_MEMORY_KEY })]);
    return { ok: true, advisory };
  } catch (e) {
    return { ok: false, error: asResumeError(e) };
  } finally {
    resuming.delete(id);
  }
}

/** Words for a failed resume (the card's typed reason). */
export function resumeFailureText(err: ResumeError): string {
  if (err.kind === "cwd_missing") return pauseCopy.couldNotResume(pauseCopy.cwdMissing);
  if (err.kind === "runner_too_old") return pauseCopy.runnerTooOld;
  if (err.kind === "unavailable") return pauseCopy.couldNotResume(pauseCopy.unavailable(err.reason));
  return pauseCopy.couldNotResume(err.message === "" ? pauseCopy.unavailable(null) : err.message);
}

export interface ResumeAllState {
  running: boolean;
  done: number;
  total: number;
}

export interface PauseActions {
  /** Ids with a resume or a pause in flight from this hook. */
  busy: ReadonlySet<string>;
  resume: (id: string) => Promise<ResumeResult | null>;
  /** Manual pause; asks first when the session is working or blocked. */
  pause: (term: TermRow, live?: { state?: string | null; blocked?: boolean }) => Promise<void>;
  keep: (id: string, on: boolean) => Promise<void>;
  resumeAll: (ids: readonly string[], isCalm: () => boolean) => Promise<void>;
  all: ResumeAllState;
}

function detail(e: unknown): string {
  if (e instanceof TermsApiError) {
    const i = e.message.indexOf(": ");
    const d = i >= 0 ? e.message.slice(i + 2).trim() : e.message.trim();
    return d === "" ? e.message : d;
  }
  return e instanceof Error ? e.message : String(e);
}

export function usePauseActions(opts: { gapMs?: number } = {}): PauseActions {
  const qc = useQueryClient();
  const confirm = useConfirmOptional();
  const gap = opts.gapMs ?? RESUME_ALL_GAP_MS;
  const [busy, setBusy] = useState<ReadonlySet<string>>(() => new Set());
  const [all, setAll] = useState<ResumeAllState>({ running: false, done: 0, total: 0 });
  const alive = useRef(true);
  useEffect(() => {
    alive.current = true;
    return () => {
      alive.current = false;
    };
  }, []);
  const mark = useCallback((id: string, on: boolean) => {
    if (!alive.current) return;
    setBusy((prev) => {
      if (prev.has(id) === on) return prev;
      const next = new Set(prev);
      if (on) next.add(id);
      else next.delete(id);
      return next;
    });
  }, []);

  const resume = useCallback(
    async (id: string): Promise<ResumeResult | null> => {
      mark(id, true);
      try {
        return await runResume(qc, id);
      } finally {
        mark(id, false);
      }
    },
    [qc, mark],
  );

  const pause = useCallback(
    async (term: TermRow, live?: { state?: string | null; blocked?: boolean }): Promise<void> => {
      const askFirst = async (): Promise<boolean> => {
        if (confirm === null) return false;
        return confirm({
          title: pauseCopy.pauseConfirmTitle,
          body: pauseCopy.pauseConfirmBody,
          confirmLabel: pauseCopy.pauseConfirmLabel,
          danger: true,
        });
      };
      // What this browser knows says the session is busy: ask first. The daemon has the final word: a working
      // session without `confirm_working` answers 409 `confirm-working` (nothing planned), and the same ask follows.
      let confirmed = pauseNeedsConfirm(term, live?.state ?? null, live?.blocked === true);
      if (confirmed && !(await askFirst())) return;
      mark(term.id, true);
      try {
        try {
          await pauseTerm(term.id, confirmed);
        } catch (e) {
          if (confirmed || !isConfirmWorking(e)) throw e;
          confirmed = true;
          if (!(await askFirst())) return;
          await pauseTerm(term.id, true);
        }
        void qc.invalidateQueries({ queryKey: ["terms"] });
        void qc.invalidateQueries({ queryKey: TERM_MEMORY_KEY });
      } catch (e) {
        toast.err(isRunnerTooOld(e) ? pauseCopy.runnerTooOld : `could not pause: ${detail(e)}`);
      } finally {
        mark(term.id, false);
      }
    },
    [qc, confirm, mark],
  );

  const keep = useCallback(
    async (id: string, on: boolean): Promise<void> => {
      mark(id, true);
      try {
        await setKeepRunning(id, on);
        if (on) toast.ok(pauseCopy.keptRunning);
        void qc.invalidateQueries({ queryKey: ["terms"] });
        void qc.invalidateQueries({ queryKey: TERM_MEMORY_KEY });
      } catch (e) {
        toast.err(`could not change keep running: ${detail(e)}`);
      } finally {
        mark(id, false);
      }
    },
    [qc, mark],
  );

  const resumeAll = useCallback(
    async (ids: readonly string[], isCalm: () => boolean): Promise<void> => {
      if (ids.length === 0) return;
      setAll({ running: true, done: 0, total: ids.length });
      let ok = 0;
      let tried = 0;
      for (const id of ids) {
        // Only while calm: a rise in pressure stops the sweep (the rest stay paused, one tap each).
        if (!isCalm() || !alive.current) break;
        if (tried > 0) await new Promise<void>((r) => setTimeout(r, gap));
        if (!isCalm() || !alive.current) break;
        tried += 1;
        const r = await resume(id);
        if (r !== null && r.ok) ok += 1;
        if (alive.current) setAll({ running: true, done: tried, total: ids.length });
      }
      if (alive.current) setAll({ running: false, done: 0, total: 0 });
      if (ok === ids.length) toast.ok(pauseCopy.resumeAllDone(ids.length));
      else toast.err(pauseCopy.resumeAllPartial(ok, ids.length));
    },
    [resume, gap],
  );

  return { busy, resume, pause, keep, resumeAll, all };
}

/** Resume through the shared actions and say what happened: a refusal names its typed reason, an advisory says memory is tight. */
export async function resumeAndReport(actions: Pick<PauseActions, "resume">, id: string): Promise<void> {
  const r = await actions.resume(id);
  if (r === null) return;
  if (!r.ok) toast.err(resumeFailureText(r.error));
  else if (r.advisory !== null) toast.info(pauseCopy.tightCaption);
}
