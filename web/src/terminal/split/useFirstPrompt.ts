// The first prompt of a launch, for the panel that writes it into its terminal.
//
// Most launches: at once. In a folder that kb has only just made it waits. Claude
// Code asks there whether the folder is trusted, before anything else, and what is
// written then answers that question or is lost. The tool names its session only
// after the question, so the text is held until the session is known, the tool
// asks nothing, and its prompt had a moment to be drawn. `now` writes it at once.
//
// In memory only, as the stash is: a page that is left while the text still waits
// gives it back for the next visit, a reload loses it.

import { useCallback, useContext, useEffect, useRef, useState, useSyncExternalStore } from "react";
import { QueryClientContext } from "@tanstack/react-query";
import type { LiveStatusRow } from "../../api/sessions";
import type { TermRow } from "../../api/terms";
import { LIVE_SESSIONS_KEY } from "../../lib/liveSessionsKey";
import { termAsks } from "../asks";
import { firstPromptWaits, stashFirstPrompt, takeFirstPrompt } from "../hub/firstPromptStash";

/** From the first sign of the session to its prompt. */
export const READY_MS = 2_500;

export interface FirstPrompt {
  /** What the panel writes, once it is time. */
  text: string | undefined;
  /** What still waits. */
  waiting: { text: string; now: () => void } | null;
}

/** The live row of session `sid` in the cache; it fetches nothing. Followed only while `sid` is given. */
function useCachedLive(sid: string | null): LiveStatusRow | undefined {
  const qc = useContext(QueryClientContext);
  const subscribe = useCallback((cb: () => void) => (qc === undefined || sid === null ? () => undefined : qc.getQueryCache().subscribe(cb)), [qc, sid]);
  return useSyncExternalStore(
    subscribe,
    () => (sid === null ? undefined : qc?.getQueryData<LiveStatusRow[]>(LIVE_SESSIONS_KEY)?.find((r) => r.session_id === sid)),
    () => undefined,
  );
}

export function useFirstPrompt(termId: string, row: TermRow | undefined, onText: () => void): FirstPrompt {
  const [text, setText] = useState<string | undefined>(undefined);
  const [held, setHeld] = useState<string | null>(null);
  const heldNow = useRef<string | null>(null);
  const told = useRef(onText);
  told.current = onText;
  // An effect, so that a second render of the same visit cannot eat it.
  useEffect(() => {
    const waits = firstPromptWaits(termId);
    const taken = takeFirstPrompt(termId);
    if (taken !== undefined) {
      if (waits) {
        heldNow.current = taken;
        setHeld(taken);
      } else setText(taken);
      told.current();
    }
    return () => {
      if (heldNow.current !== null) stashFirstPrompt(termId, heldNow.current, true);
      heldNow.current = null;
    };
  }, [termId]);
  const now = useCallback(() => {
    if (heldNow.current === null) return;
    setText(heldNow.current);
    heldNow.current = null;
    setHeld(null);
  }, []);
  const live = useCachedLive(held === null ? null : (row?.session_id ?? null));
  const ready = !!row?.session_id && !termAsks(row, live) && !row.pane_dead && !row.stale;
  useEffect(() => {
    if (held === null || !ready) return;
    const t = setTimeout(now, READY_MS);
    return () => clearTimeout(t);
  }, [held, ready, now]);
  return { text, waiting: held === null ? null : { text: held, now } };
}
