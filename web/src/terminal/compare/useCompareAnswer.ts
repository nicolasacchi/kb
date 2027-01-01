// The answer of one column: the text of the turn that began with the question, growing while it is written. Read the
// way the Conversation view reads (the same hooks, routes and cache): the captured turns, and the terminal's live tail
// beyond them. The tail is polled only while the agent works and the page is in sight, at the page's one pace; when
// the agent has stopped and the capture is behind, it is read once.

import { useEffect, useMemo, useRef, useState } from "react";
import type { Turn } from "../../api/generated/Turn";
import { useConvTail, type TailPace } from "../../hooks/useConvTail";
import { useConvTurns } from "../../hooks/useConvTurns";
import { captureFailure, isStaleCapture } from "../convview/convState";
import { mergeTail, newestHeldId, reuseTail, type MergedTail } from "../convview/mergeTail";
import type { HubRow } from "../hub/termHub";
import { captureMtime } from "../rail/conversationRows";
import { MAX_BACK, TAIL_WAIT_MS } from "../review/lastAnswer";
import { CAPTURE_SLACK_SECS } from "../review/turnFiles";
import { answerTo, beforeAsked, lastText, onItsWay, quietSince, writtenText, type Asked } from "./compareModel";

/** The query cache tells its readers one task after a window of turns lands. */
const SETTLE_MS = 100;

export interface CompareAnswer {
  /** `waiting`: the question was sent a moment ago and the agent has not begun. */
  readonly state: "loading" | "failed" | "waiting" | "ready";
  /** Whether it is the answer to the question; false: the question was not found, and this is the last answer. */
  readonly found: boolean;
  /** The conversation went on with another prompt. */
  readonly later: boolean;
  /** Null when the agent wrote none. */
  readonly text: string | null;
  /** More may come: it is not to be copied or saved yet. */
  readonly growing: boolean;
  /** The message that is being written is longer than what is known of it. */
  readonly cut: boolean;
  /** The turn the text is in, for a note; its id is null when it has none that will still name it later. */
  readonly turn: { readonly id: string | null; readonly ts: string | null } | null;
  /** `old`: the capture ends before the turn did, and the terminal gave nothing newer. `terminal`: what the agent writes now cannot be read. */
  readonly missing: "old" | "terminal" | null;
  /** Unix seconds of the capture's last entry; null when not known. */
  readonly captured: number | null;
}

const NONE: readonly Turn[] = [];

export function useCompareAnswer({
  termId,
  sid,
  row,
  asked,
  now,
  pace,
}: {
  termId: string;
  sid: string | undefined;
  /** Null: the terminal is gone. */
  row: HubRow | null;
  /** Null when the question is not known, or was not sent to this terminal. */
  asked: Asked | null;
  now: number;
  pace: TailPace;
}): CompareAnswer & { retry: () => void } {
  const { value, query, total, loadedFrom, loadOlder } = useConvTurns(sid, { enabled: true });
  const held = useMemo(() => value?.windows.flatMap((w) => w.turns) ?? NONE, [value]);
  const after = useMemo(() => newestHeldId(held), [held]);
  const gen = value?.captureGen ?? "";
  const captured = captureMtime(gen);

  const working = row?.run === "working";
  const open = sid !== undefined && row !== null && row.run !== "ended";
  const quiet = row === null ? null : quietSince(row);
  const behind = value !== undefined && (captured === null || (quiet !== null && quiet - captured > CAPTURE_SLACK_SECS));
  // One read of the tail per capture held. An answer from before the turn ended does not count.
  const [read, setRead] = useState<string | null | undefined>(undefined);
  const { result, writing } = useConvTail(termId, sid ?? "", {
    open,
    working,
    catchUp: behind && read !== after,
    ready: value !== undefined,
    after,
    pace,
  });
  const answered = result !== undefined && result.requestedAfter === after && (!result.available || quiet === null || result.asOfUnix >= quiet);
  useEffect(() => {
    if (answered) setRead(after);
  }, [answered, after]);
  // The rest of the turn is on its way, but it is not waited for longer than a moment.
  const catching = open && !working && behind && !answered;
  const [late, setLate] = useState(false);
  useEffect(() => {
    if (!catching) {
      setLate(false);
      return;
    }
    const timer = window.setTimeout(() => setLate(true), TAIL_WAIT_MS);
    return () => window.clearTimeout(timer);
  }, [catching]);
  const waiting = catching && !late;

  const before = useRef<MergedTail | undefined>(undefined);
  const merged = useMemo(() => (before.current = reuseTail(before.current, mergeTail(held, result, { sid }))), [held, result, sid]);
  const turns = useMemo(() => [...held.map((t) => merged.replacements.get(t.id) ?? t), ...merged.turns], [held, merged]);
  const answer = useMemo(() => answerTo(turns, asked), [turns, asked]);
  const last = useMemo(() => lastText(answer.turns), [answer]);

  // The question stands further up than what is loaded: older turns are loaded down to the time it was sent.
  const step = `${gen} ${loadedFrom}`;
  const [sought, setSought] = useState<string | null>(null);
  const seeking =
    asked !== null &&
    !answer.found &&
    loadedFrom !== undefined &&
    loadedFrom > 0 &&
    total - loadedFrom < MAX_BACK &&
    !beforeAsked(held[0], asked.at) &&
    sought !== step;
  useEffect(() => {
    if (!seeking) return;
    let here = true;
    let timer: number | undefined;
    void loadOlder()
      // Without them the column shows the last answer, and says so.
      .catch(() => undefined)
      .finally(() => {
        if (here) timer = window.setTimeout(() => setSought(step), SETTLE_MS);
      });
    return () => {
      here = false;
      window.clearTimeout(timer);
    };
  }, [seeking, step, loadOlder]);

  const words = answer.later ? null : writtenText(writing);
  const own = last === null ? null : last.turn;
  // An id made for one answer of the tail would name another turn later.
  const named = own !== null && (held.includes(own) || result?.turns.some((t) => t.id === own.id && !t.stable) !== true);

  let missing: CompareAnswer["missing"] = null;
  if (open && !answer.later) {
    const live = row?.live ?? undefined;
    if (working) missing = result !== undefined && !result.available && result.reason !== "not-found" ? "terminal" : null;
    else if (behind && merged.turns.length === 0 && merged.replacements.size === 0) {
      const fresh = answered && result?.available === true && !merged.gap;
      if (!fresh && (merged.gap || isStaleCapture(live, gen) || captureFailure(live) !== undefined)) missing = "old";
    }
  }

  let state: CompareAnswer["state"] = "ready";
  if (value === undefined) state = query.isError ? "failed" : "loading";
  else if (!answer.found) {
    if (asked !== null && row !== null && onItsWay(row, asked, now)) state = "waiting";
    else if (seeking || waiting) state = "loading";
  }
  const current: CompareAnswer = {
    state,
    found: answer.found,
    later: answer.later,
    text: words ?? last?.text ?? null,
    growing: !answer.later && (working || waiting),
    cut: words !== null && writing?.cut === true,
    turn: own === null ? null : { id: named ? own.id : null, ts: own.ts },
    missing,
    captured,
  };
  // What is there stays while something newer is looked for.
  const shown = useRef<CompareAnswer | null>(null);
  if (state === "ready") shown.current = current;
  const { refetch } = query;
  return { ...(state === "loading" && shown.current !== null ? shown.current : current), retry: () => void refetch() };
}
