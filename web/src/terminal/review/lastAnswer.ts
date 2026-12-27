// What a card of the To review page says of its terminal: the operator's last prompt, the agent's last answer and the
// files that exchange changed. Read the way the Conversation view reads (the same hooks, routes and cache): the
// newest capture's turns, and once from the terminal's live tail when the capture is older than the end of the turn.
//
// Nothing here polls. A card that has its text reads again when a new capture lands (the bridge says so) and when
// its terminal finishes another turn (the card is another one then).

import { useEffect, useMemo, useRef, useState } from "react";
import type { LiveStatusRow } from "../../api/generated/LiveStatusRow";
import type { Turn } from "../../api/generated/Turn";
import { useConvTail } from "../../hooks/useConvTail";
import { useConvTurns } from "../../hooks/useConvTurns";
import { useConversation } from "../../hooks/useConversation";
import { groupTurns } from "../convview/convKinds";
import { captureFailure, isStaleCapture, promptText } from "../convview/convState";
import { mergeTail, newestHeldId } from "../convview/mergeTail";
import { fullAnswerOf } from "../rail/convAnswer";
import { captureMtime } from "../rail/conversationRows";

/** A capture's time is that of the session's last entry; the report that the turn ended comes a moment after it. */
export const CAPTURE_SLACK_SECS = 5;
/** The terminal's tail is not waited for longer than this: the capture's text is shown then. */
export const TAIL_WAIT_MS = 4_000;
/** The turns of a longer run are not all loaded for one line about its files. */
export const MAX_BACK = 200;

export interface Exchange {
  /** The prompt as the operator wrote it; null when it is further up than what is loaded. */
  readonly prompt: string | null;
  /** The agent's turns since. */
  readonly answers: readonly Turn[];
}

/** The last prompt and what the agent did since. A human turn without words of its own (a notice) is no prompt. */
export function lastExchange(turns: readonly Turn[]): Exchange {
  const { blocks } = groupTurns(turns);
  let prompt: string | null = null;
  let from = blocks.length;
  while (from > 0 && prompt === null) {
    from -= 1;
    const { human } = blocks[from];
    const said = human === null ? "" : promptText(human).trim();
    if (said !== "") prompt = said;
  }
  return { prompt, answers: blocks.slice(from).flatMap((b) => b.assistants) };
}

const EDIT_TOOLS: ReadonlySet<string> = new Set(["edit", "multiedit", "write", "notebookedit"]);

/** The files the agent itself edited or wrote in these turns, each once, in order. A call that failed changed nothing. */
export function changedFiles(turns: readonly Turn[]): string[] {
  const out = new Set<string>();
  for (const t of turns) {
    for (const it of t.items) {
      if (it.item !== "ToolCall" || it.result?.is_error === true) continue;
      const diff = it.view?.view === "diff" ? it.view : null;
      const path = diff !== null ? (diff.path ?? it.path_for_link) : EDIT_TOOLS.has(it.name.toLowerCase()) ? it.path_for_link : null;
      if (path) out.add(path);
    }
  }
  return [...out];
}

/** Where the text is from. `old`: the capture ends before the turn did, and the terminal had nothing newer to give. */
export type Source = "capture" | "terminal" | "old";

export interface LastAnswer {
  readonly state: "loading" | "failed" | "ready";
  readonly prompt: string | null;
  /** The agent's last text; null when it wrote none. */
  readonly text: string | null;
  readonly files: readonly string[];
  /** The agent's turns since that prompt, as far as they are loaded. */
  readonly answers: readonly Turn[];
  /** The start of the exchange is not loaded: there may be more files. */
  readonly partial: boolean;
  readonly source: Source;
  /** Unix seconds of the capture's last entry; null when not known. */
  readonly captured: number | null;
  /** The newest turn shown, for the look the operator leaves; null when it has no id of its own yet. */
  readonly newest: string | null;
}

export interface Wanted {
  readonly termId: string;
  readonly sid: string;
  readonly live: LiveStatusRow | null;
  /** Unix seconds the turn ended. */
  readonly finished: number;
  /** Nothing is read before this is true. */
  readonly load: boolean;
}

export function useLastAnswer({ termId, sid, live, finished, load }: Wanted): LastAnswer & { retry: () => void } {
  const { value, query, loadedFrom, loadThrough } = useConvTurns(sid, { enabled: load });
  const held = useMemo(() => (value?.windows ?? []).flatMap((w) => w.turns), [value]);
  const after = useMemo(() => newestHeldId(held), [held]);
  const gen = value?.captureGen ?? "";
  const captured = captureMtime(gen);
  const behind = value !== undefined && (captured === null || finished - captured > CAPTURE_SLACK_SECS);

  // One read of the tail per capture held. An answer from before the turn ended does not count.
  const [asked, setAsked] = useState<string | null | undefined>(undefined);
  const { result } = useConvTail(termId, sid, {
    open: load,
    working: false,
    catchUp: behind && asked !== after,
    ready: value !== undefined,
    after,
  });
  const answered = result !== undefined && result.requestedAfter === after && (!result.available || result.asOfUnix >= finished);
  useEffect(() => {
    if (answered) setAsked(after);
  }, [answered, after]);
  const [late, setLate] = useState(false);
  const waiting = load && behind && !answered && !late;
  useEffect(() => {
    if (!waiting) return;
    const timer = window.setTimeout(() => setLate(true), TAIL_WAIT_MS);
    return () => window.clearTimeout(timer);
  }, [waiting]);

  const merged = useMemo(() => mergeTail(held, result, { sid }), [held, result, sid]);
  const turns = useMemo(() => [...held.map((t) => merged.replacements.get(t.id) ?? t), ...merged.turns], [held, merged]);
  const exchange = useMemo(() => lastExchange(turns), [turns]);

  // The prompt stands further up: the list of prompts says where, and the turns down from it are loaded.
  const further = exchange.prompt === null && loadedFrom !== undefined && loadedFrom > 0;
  const rows = useConversation(load && further ? sid : undefined).data;
  const row = rows?.kind === "ok" ? rows.conversation.rows[rows.conversation.rows.length - 1] : undefined;
  const sought = useRef<string | null>(null);
  useEffect(() => {
    if (row === undefined || loadedFrom === undefined || loadedFrom <= row.n || loadedFrom - row.n > MAX_BACK) return;
    const what = `${gen} ${row.n}`;
    if (sought.current === what) return;
    sought.current = what;
    // Without them the card says a little less.
    void loadThrough(row.n).catch(() => undefined);
  }, [row, loadedFrom, loadThrough, gen]);

  const text = useMemo(() => fullAnswerOf(exchange.answers, 0, null), [exchange]);
  const files = useMemo(() => changedFiles(exchange.answers), [exchange]);
  const newest = useMemo(() => {
    const shown = turns.filter((t) => !t.sidechain);
    const last = shown[shown.length - 1];
    if (last === undefined) return null;
    return !held.includes(last) && result?.turns.some((t) => t.id === last.id && !t.stable) === true ? null : last.id;
  }, [turns, held, result]);

  let source: Source = "capture";
  if (merged.turns.length > 0 || merged.replacements.size > 0) source = "terminal";
  else if (behind) {
    const fresh = answered && result?.available === true && !merged.gap;
    const beat = live ?? undefined;
    if (!fresh && (merged.gap || isStaleCapture(beat, gen) || captureFailure(beat) !== undefined)) source = "old";
  }

  const state = value !== undefined ? (waiting ? "loading" : "ready") : query.isError ? "failed" : "loading";
  const now: LastAnswer = {
    state,
    prompt: exchange.prompt ?? row?.prompt ?? null,
    text,
    files,
    answers: exchange.answers,
    partial: exchange.prompt === null && further,
    source,
    captured,
    newest,
  };
  // While a new capture is read the text that is there stays.
  const shown = useRef<LastAnswer | null>(null);
  if (state === "ready") shown.current = now;
  const { refetch } = query;
  return { ...(shown.current ?? now), retry: () => void refetch() };
}
