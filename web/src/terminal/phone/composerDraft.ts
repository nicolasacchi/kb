// The message written in a terminal's message field and not sent yet, as this browser keeps it. Apart from the field, so
// that a page can ask whether there is one without loading it.

/** A draft is kept per terminal for a day (client UI state, never terminal bytes). */
export const DRAFT_TTL_MS = 24 * 3600 * 1000;
const DRAFT_PREFIX = "kb.term.draft.";
const draftKey = (termId: string): string => `${DRAFT_PREFIX}${termId}`;

/**
 * Remove every expired or unreadable draft of the `kb.term.draft.` family (any
 * terminal's): a draft of a terminal that is never opened again is otherwise
 * never swept. Other keys are never touched. Drafts are plaintext in
 * localStorage (docs/kb-term.md says so).
 */
export function sweepDrafts(now: number = Date.now()): void {
  try {
    const stale: string[] = [];
    for (let i = 0; i < localStorage.length; i += 1) {
      const k = localStorage.key(i);
      if (k === null || !k.startsWith(DRAFT_PREFIX)) continue;
      try {
        const v = JSON.parse(localStorage.getItem(k) ?? "null") as { t?: unknown; at?: unknown } | null;
        if (v === null || typeof v.t !== "string" || typeof v.at !== "number" || now - v.at > DRAFT_TTL_MS) stale.push(k);
      } catch {
        stale.push(k);
      }
    }
    for (const k of stale) localStorage.removeItem(k);
  } catch {
    // storage blocked: nothing to sweep
  }
}

export function loadDraft(termId: string): string {
  try {
    const raw = localStorage.getItem(draftKey(termId));
    if (raw === null) return "";
    const v = JSON.parse(raw) as { t?: unknown; at?: unknown };
    if (typeof v.t !== "string" || typeof v.at !== "number" || Date.now() - v.at > DRAFT_TTL_MS) {
      localStorage.removeItem(draftKey(termId));
      return "";
    }
    return v.t;
  } catch {
    return "";
  }
}

export function saveDraft(termId: string, text: string): void {
  try {
    if (text === "") localStorage.removeItem(draftKey(termId));
    else localStorage.setItem(draftKey(termId), JSON.stringify({ t: text, at: Date.now() }));
  } catch {
    // storage full or blocked: the draft just does not survive
  }
}
