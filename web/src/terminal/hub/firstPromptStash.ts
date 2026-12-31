// HUBPROMPT — the in-memory handoff from the launch dialog to the terminal
// page. Never `history.state`, a URL, storage or the query cache: the text may
// hold secrets, so it lives only in this module and is consumed once.

const STASH = new Map<string, string>();
/** Those that wait until their tool is ready (`split/useFirstPrompt.ts`). */
const WAITS = new Set<string>();

export function stashFirstPrompt(termId: string, text: string, waits = false): void {
  STASH.set(termId, text);
  if (waits) WAITS.add(termId);
  else WAITS.delete(termId);
}

/** Whether the stashed text must not be written the moment the terminal is there. Asked before it is taken. */
export const firstPromptWaits = (termId: string): boolean => WAITS.has(termId);

/** Returns the stashed text once, then undefined. */
export function takeFirstPrompt(termId: string): string | undefined {
  const t = STASH.get(termId);
  STASH.delete(termId);
  WAITS.delete(termId);
  return t;
}

/** Terminals whose message this page has taken from the daemon: a list read before that may still name it. */
const TAKEN = new Set<string>();
export const noteTaken = (termId: string): void => void TAKEN.add(termId);
export const wasTaken = (termId: string): boolean => TAKEN.has(termId);

/** Test seam. */
export function resetFirstPromptStash(): void {
  STASH.clear();
  WAITS.clear();
  TAKEN.clear();
}
