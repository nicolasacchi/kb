// RUNS - what this page knows of the small terminals of one terminal: one store for each, shared by
// every view of it. The daemon sends no event for a run, so the list is asked for while somebody
// looks: about once a second while a command is at work, otherwise once when a view opens and when
// the page comes back. In memory only.

import { useMemo, useSyncExternalStore } from "react";
import type { TermRun } from "../../api/generated/TermRun";
import type { TermRunGo } from "../../api/generated/TermRunGo";
import type { TermRunStart } from "../../api/generated/TermRunStart";
import { closeTermRun, findPrograms, goTermRun, listTermRuns, PROGRAM_NAMES_MAX, startTermRun, stopTermRun } from "../../api/termRuns";
import { DriveError } from "../phone/driveError";
import { noteOpenRuns } from "./openRuns";

export const RUN_POLL_MS = 1_000;
/** After a read that failed, while a command is at work. */
const RETRY_MS = 3_000;

const PROBLEM = "urn:kb:errors:terminal-";
const TOO_OLD: ReadonlySet<string> = new Set([`${PROBLEM}runner-too-old`, `${PROBLEM}run-tap-too-old`]);

export interface RunsFacts {
  /** `off`: the daemon runs no commands for this terminal. */
  state: "asking" | "ready" | "off";
  /** The one line of a machine whose kb-term is too old. */
  tooOld: string | null;
  runs: readonly TermRun[];
  /** Names that were looked up. */
  programs: ReadonlyMap<string, boolean>;
}

const NOTHING: RunsFacts = { state: "asking", tooOld: null, runs: [], programs: new Map() };

const typeOf = (e: unknown): string => (e instanceof DriveError ? (e.type ?? "") : "");

export class RunsStore {
  private facts: RunsFacts = NOTHING;
  private readonly listeners = new Set<() => void>();
  private timer = 0;
  private asking = false;
  private again = false;
  /** Moves with every change this page made: a list that was asked for before one is not the newest. */
  private changes = 0;
  private wanted = new Set<string>();

  constructor(readonly termId: string) {}

  getState = (): RunsFacts => this.facts;

  subscribe = (fn: () => void): (() => void) => {
    this.listeners.add(fn);
    if (this.listeners.size === 1) {
      document.addEventListener("visibilitychange", this.onShown);
      void this.refresh();
    }
    return () => {
      this.listeners.delete(fn);
      if (this.listeners.size > 0) return;
      document.removeEventListener("visibilitychange", this.onShown);
      window.clearTimeout(this.timer);
    };
  };

  private readonly onShown = (): void => {
    if (!document.hidden) void this.refresh();
  };

  private set(next: Partial<RunsFacts>): void {
    this.facts = { ...this.facts, ...next };
    noteOpenRuns(this.termId, this.facts.runs.length);
    for (const fn of [...this.listeners]) fn();
  }

  private setRuns(runs: readonly TermRun[]): void {
    const old = new Map(this.facts.runs.map((r) => [r.run, r]));
    // A run that did not change keeps its identity, and a list that did not change is no news.
    const next = runs.map((r) => {
      const was = old.get(r.run);
      return was !== undefined && JSON.stringify(was) === JSON.stringify(r) ? was : r;
    });
    const same = next.length === this.facts.runs.length && next.every((r, i) => r === this.facts.runs[i]);
    if (!same || this.facts.state !== "ready" || this.facts.tooOld !== null) this.set({ runs: next, state: "ready", tooOld: null });
  }

  private plan(ms: number): void {
    window.clearTimeout(this.timer);
    if (this.listeners.size === 0 || document.hidden || !this.facts.runs.some((r) => r.state === "running")) return;
    this.timer = window.setTimeout(() => void this.refresh(), ms);
  }

  refresh = async (): Promise<void> => {
    if (this.asking) {
      this.again = true;
      return;
    }
    this.asking = true;
    window.clearTimeout(this.timer);
    const changes = this.changes;
    let wait = RUN_POLL_MS;
    try {
      const { runs } = await listTermRuns(this.termId);
      if (changes === this.changes) this.setRuns(runs);
      else this.again = true;
    } catch (e) {
      wait = RETRY_MS;
      if (TOO_OLD.has(typeOf(e))) this.set({ state: "ready", tooOld: (e as DriveError).detail, runs: [] });
      else if (e instanceof DriveError && (e.status === 404 || e.status === 403)) this.set({ state: "off", runs: [] });
    } finally {
      this.asking = false;
    }
    if (this.again) {
      this.again = false;
      void this.refresh();
    } else this.plan(wait);
  };

  /** The answer of a call that changed `run`; null: it is gone. */
  private put(id: string, run: TermRun | null): void {
    this.changes += 1;
    const rest = this.facts.runs.filter((r) => r.run !== id);
    this.setRuns(run === null ? rest : [...rest, run]);
    this.plan(RUN_POLL_MS);
  }

  async start(start: TermRunStart): Promise<void> {
    const over = this.facts.runs.filter((r) => r.block === start.block && r.state !== "running");
    const run = await startTermRun(this.termId, start);
    this.put(run.run, run);
    // Started again: the one before it has no place on the page any more.
    for (const old of over) void this.close(old.run).catch(() => undefined);
  }

  async go(run: string, go: TermRunGo): Promise<void> {
    const next = await goTermRun(this.termId, run, go);
    this.put(run, next);
  }

  async stop(run: string): Promise<void> {
    const next = await stopTermRun(this.termId, run);
    this.put(run, next);
  }

  /** False: it would not end, and stays. */
  async close(run: string): Promise<boolean> {
    const { closed } = await closeTermRun(this.termId, run);
    if (closed) this.put(run, null);
    else void this.refresh();
    return closed;
  }

  /** Look these names up, once; what several blocks ask for in one go is one question. */
  ask(names: readonly string[]): void {
    const first = this.wanted.size === 0;
    for (const n of names) if (!this.facts.programs.has(n)) this.wanted.add(n);
    if (first && this.wanted.size > 0) queueMicrotask(() => void this.look());
  }

  private async look(): Promise<void> {
    const names = [...this.wanted];
    this.wanted = new Set();
    for (let i = 0; i < names.length; i += PROGRAM_NAMES_MAX) {
      const part = names.slice(i, i + PROGRAM_NAMES_MAX);
      try {
        const { found } = await findPrograms(this.termId, part);
        const programs = new Map(this.facts.programs);
        part.forEach((n, k) => programs.set(n, found[k] === true));
        this.set({ programs });
      } catch {
        // No answer, no button. The next view of a block asks again.
        return;
      }
    }
  }
}

const stores = new Map<string, RunsStore>();

export function runsStore(termId: string): RunsStore {
  let s = stores.get(termId);
  if (s === undefined) {
    s = new RunsStore(termId);
    stores.set(termId, s);
  }
  return s;
}

/** Tests: a clean slate. */
export function __resetRunsStores(): void {
  stores.clear();
}

/** What a view needs to offer the commands of its answers. */
export interface RunsHost {
  harness: string;
  store: RunsStore;
}

/** RUNS: null where the daemon does not offer it. */
export function useRunsHost(termId: string, harness: string, on: boolean): RunsHost | null {
  return useMemo(() => (on ? { harness, store: runsStore(termId) } : null), [on, harness, termId]);
}

const noStore = (): (() => void) => () => undefined;
const noFacts = (): RunsFacts => NOTHING;

export function useRunsFacts(store: RunsStore | null): RunsFacts {
  return useSyncExternalStore(store?.subscribe ?? noStore, store?.getState ?? noFacts);
}
