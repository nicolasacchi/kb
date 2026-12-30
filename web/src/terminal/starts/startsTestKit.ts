// Synthetic answers of `/api/term-starts`. Imported by tests only.
import type { QueryClient } from "@tanstack/react-query";
import { TERM_STARTS_KEY, type TermStartProject, type TermStarts } from "./startsApi";

/** What the clock of the pages says where `useNowTick` is mocked, in unix seconds. */
export const NOW_SECS = 1_000_000_000;

export function mkProject(name: string, o: Partial<Omit<TermStartProject, "last">> & { last?: Partial<TermStartProject["last"]> } = {}): TermStartProject {
  const { last, ...rest } = o;
  const p = { id: `p-${name}`, name, cwd: `/w/${name}`, harness: "omp", starts_30d: 3, last_start_unix: NOW_SECS - 7200, active_unix: NOW_SECS - 3600, ...rest };
  return {
    ...p,
    last: { session_id: `s-${name}`, name: `Work on ${name}`, harness: p.harness, cwd: p.cwd, active_unix: p.active_unix, running: false, ...last },
  };
}

export const mkStarts = (projects: TermStartProject[], o: Partial<TermStarts> = {}): TermStarts => ({
  projects,
  models: {},
  ...o,
});

/** The answer is held already: without projects the launcher opens at its form. */
export function seedStarts(qc: QueryClient, starts: TermStarts = mkStarts([])): void {
  qc.setQueryData(TERM_STARTS_KEY, starts);
}
