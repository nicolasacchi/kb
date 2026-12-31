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
//
// A project from a repository starts when no page may be open (`fromrepo/`). Its text is
// kept on the host, and every page that shows the terminal shows it. The one that writes
// it takes it at that moment, and then no other gets it.

import { useCallback, useContext, useEffect, useRef, useState, useSyncExternalStore } from "react";
import { QueryClientContext } from "@tanstack/react-query";
import type { LiveStatusRow } from "../../api/sessions";
import type { TermRow } from "../../api/terms";
import { LIVE_SESSIONS_KEY } from "../../lib/liveSessionsKey";
import { termAsks } from "../asks";
import { firstMessage } from "../fromrepo/clonesApi";
import { firstPromptWaits, noteTaken, stashFirstPrompt, takeFirstPrompt, wasTaken } from "../hub/firstPromptStash";
import { newKey } from "../owncopy/useOwnCopy";

/** From the first sign of the session to its prompt. */
export const READY_MS = 2_500;
/** After a try to read or to take the text that got no answer. */
export const TAKE_AGAIN_MS = 5_000;

/** This page, for the text that only one may write. */
const PAGE = newKey();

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
  // The text that is held is the host's.
  const kept = useRef<"no" | "yes" | "taking">("no");
  const [tries, setTries] = useState(0);
  const [reads, setReads] = useState(0);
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
      if (heldNow.current !== null && kept.current === "no") stashFirstPrompt(termId, heldNow.current, true);
      heldNow.current = null;
      kept.current = "no";
    };
  }, [termId]);
  const isKept = row?.first_message === true;
  useEffect(() => {
    if (!isKept || heldNow.current !== null || wasTaken(termId)) return;
    const ctl = new AbortController();
    let again: ReturnType<typeof setTimeout> | undefined;
    firstMessage(termId, PAGE, false, ctl.signal).then(
      (there) => {
        if (there === undefined || ctl.signal.aborted || heldNow.current !== null) return;
        kept.current = "yes";
        heldNow.current = there;
        setHeld(there);
        told.current();
      },
      () => {
        // A phone that lost the network for a moment: nothing else would ask again.
        if (!ctl.signal.aborted) again = setTimeout(() => setReads((n) => n + 1), TAKE_AGAIN_MS);
      },
    );
    return () => {
      ctl.abort();
      clearTimeout(again);
    };
  }, [termId, isKept, reads]);
  const now = useCallback(() => {
    if (heldNow.current === null || kept.current === "taking") return;
    const write = (mine: string | undefined): void => {
      if (mine !== undefined) setText(mine);
      heldNow.current = null;
      kept.current = "no";
      setHeld(null);
    };
    if (kept.current === "no") {
      write(heldNow.current);
      return;
    }
    kept.current = "taking";
    firstMessage(termId, PAGE, true).then(
      (mine) => {
        // Left meanwhile: the text is this page's, for the next visit.
        if (kept.current !== "taking") {
          if (mine !== undefined) stashFirstPrompt(termId, mine, true);
        } else write(mine);
        noteTaken(termId);
      },
      () => {
        if (kept.current !== "taking") return;
        kept.current = "yes";
        setTries((n) => n + 1);
      },
    );
  }, [termId]);
  const live = useCachedLive(held === null ? null : (row?.session_id ?? null));
  const ready = !!row?.session_id && !termAsks(row, live) && !row.pane_dead && !row.stale;
  useEffect(() => {
    if (held === null || !ready) return;
    const t = setTimeout(now, tries === 0 ? READY_MS : TAKE_AGAIN_MS);
    return () => clearTimeout(t);
  }, [held, ready, now, tries]);
  return { text, waiting: held === null ? null : { text: held, now } };
}
