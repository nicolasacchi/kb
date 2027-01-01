// BPH-S3 — the pause half of the app-wide notifier (mounted by NotifyHost): toasts for a pause by policy
// (batched), an out-of-memory kill, "nothing idle can be paused", and dry-run's "Would pause". It reads the
// SAME `["terms"]` rows NotifyHost already holds and the shared `["term","memory"]` query; it adds no stream
// and no fetch of its own beyond that one finite-stale read (#23/#24). `[terminal.pause] notify = false` silences
// them all; the snapshots still advance, so turning it on again does not replay old events. With several pages of kb
// open one of them says each (`notify/windows.ts`).

import { useEffect, useRef } from "react";
import { useQueryClient } from "@tanstack/react-query";
import { useNavigate } from "react-router-dom";
import type { LiveStatusRow } from "../../api/generated/LiveStatusRow";
import { pauseTerm } from "../../api/pause";
import type { TermRow } from "../../api/terms";
import { toast } from "../../lib/toast";
import { joinHub, buildHubUrl } from "../hub/termHub";
import { loadPrefs } from "../hub/termPrefs";
import { aboutOf } from "../notify/places";
import { ALONE, pagesKnown, voice, type Voice } from "../notify/windows";
import { pauseCopy } from "./pauseCopy";
import {
  INITIAL_MEM_NOTE_STATE,
  derivePauseNotes,
  foldPauseNotes,
  memNoteText,
  nextMemoryNotes,
  pauseNoteText,
  type MemNoteState,
  type PauseNote,
  type PauseSnap,
} from "./pauseNotify";
import { endedKind } from "./pauseModel";
import { resumeFailureText, runResume, TERM_MEMORY_KEY, useTermMemory } from "./usePause";

/** `say` hears which part is this page's: at once where no other page can be asked. */
function withVoice(say: (v: Voice) => void): void {
  if (pagesKnown()) void voice().then(say);
  else say(ALONE);
}

/** Pauses landing within this window fold into one line. */
export const PAUSE_BATCH_MS = 4000;

function usePauseNotifications(admitted: boolean, settled: boolean, terms: readonly TermRow[], live: readonly LiveStatusRow[]): void {
  const qc = useQueryClient();
  const navigate = useNavigate();
  const navRef = useRef(navigate);
  navRef.current = navigate;
  const prev = useRef<PauseSnap[] | null>(null);
  const buffer = useRef<PauseNote[]>([]);
  const timer = useRef<ReturnType<typeof setTimeout> | null>(null);
  const names = useRef<Map<string, string>>(new Map());
  const memState = useRef<MemNoteState>(INITIAL_MEM_NOTE_STATE);
  const { mem } = useTermMemory({ enabled: admitted });
  const notify = mem === null || mem.notify;
  const notifyRef = useRef(notify);
  notifyRef.current = notify;

  const resume = (id: string): void => {
    void runResume(qc, id).then((r) => {
      if (r !== null && !r.ok) toast.err(resumeFailureText(r.error));
    });
  };

  const flush = (): void => {
    timer.current = null;
    const found = buffer.current;
    buffer.current = [];
    if (!notifyRef.current) return;
    withVoice((v) => {
      for (const n of foldPauseNotes(found.filter((f) => f.kind === "paused_many" || v.toast(aboutOf(f.id))))) {
        const text = pauseNoteText(n);
        if (n.kind === "paused_many") toast.info(text, { label: pauseCopy.notifyAction.show, onClick: () => navRef.current(buildHubUrl()) });
        else toast.info(text, { label: pauseCopy.notifyAction.resume, onClick: () => resume(n.id) });
      }
    });
  };

  useEffect(() => {
    if (!admitted) {
      prev.current = null;
      buffer.current = [];
      return;
    }
    if (!settled) return;
    const hub = joinHub(terms, live, loadPrefs());
    names.current = new Map(hub.map((h) => [h.term.id, h.title === h.project ? h.title : `${h.project}/${h.title}`]));
    const snaps: PauseSnap[] = hub.map((h) => ({
      id: h.term.id,
      kind: endedKind(h.term),
      by: h.term.ended?.by ?? null,
      name: h.title,
      freedBytes: h.term.ended?.freed_bytes_est ?? undefined,
      usedBytes: h.term.ended?.memory?.peak_bytes ?? h.term.ended?.memory?.anon_bytes ?? undefined,
    }));
    const fresh = derivePauseNotes(prev.current, snaps);
    prev.current = snaps;
    if (fresh.length === 0 || !notifyRef.current) return;
    buffer.current.push(...fresh);
    if (timer.current === null) timer.current = setTimeout(flush, PAUSE_BATCH_MS);
    // flush reads refs only; the effect re-runs on every row change by design.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [admitted, settled, terms, live]);

  useEffect(
    () => () => {
      if (timer.current !== null) clearTimeout(timer.current);
    },
    [],
  );

  useEffect(() => {
    if (!admitted || mem === null) return;
    const { state, notes } = nextMemoryNotes(memState.current, mem, Math.floor(Date.now() / 1000));
    memState.current = state;
    if (!mem.notify || notes.length === 0) return;
    withVoice((v) => {
      for (const n of notes) {
        if (!v.toast(n.kind === "nothing_idle" ? null : aboutOf(n.id))) continue;
        if (n.kind === "nothing_idle") {
          toast.info(memNoteText(n, ""));
          continue;
        }
        const name = names.current.get(n.id) ?? n.id;
        toast.info(memNoteText(n, name), {
          label: pauseCopy.notifyAction.pauseIt,
          onClick: () => {
            void pauseTerm(n.id, {})
              .then(() => qc.invalidateQueries({ queryKey: ["terms"] }))
              .then(() => qc.invalidateQueries({ queryKey: TERM_MEMORY_KEY }))
              .catch((e: unknown) => toast.err(`Could not pause: ${e instanceof Error ? e.message : String(e)}`));
          },
        });
      }
    });
  }, [admitted, mem, qc]);
}

/** Mount point for the host: renders nothing, runs the notifications. */
export function PauseNotifier({
  settled,
  terms,
  live,
}: {
  settled: boolean;
  terms: readonly TermRow[];
  live: readonly LiveStatusRow[];
}): null {
  usePauseNotifications(true, settled, terms, live);
  return null;
}
