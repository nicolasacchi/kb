// RUNS - how many small terminals this page knows of for a terminal. Apart from `runsStore.ts`: who asks
// (the End button) is in the page's first chunk, and the client of the runs is not.

const counts = new Map<string, number>();

export const openRunsOf = (termId: string): number => counts.get(termId) ?? 0;

export function noteOpenRuns(termId: string, n: number): void {
  if (n === 0) counts.delete(termId);
  else counts.set(termId, n);
}
