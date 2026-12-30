// TAILSPA - the client of `GET /api/terms/{id}/conversation/tail` (`kb-conv-tail/1`), the terminal
// tier's live tail of the Conversation view: what the bound session's transcript holds beyond the last
// capture, including the turn still being written. The wire shape is copied from the server route
// (`crates/kb-server/src/terminal/conv_tail.rs`, `docs/http-api.md`); it is not in `generated/` because
// the response is composed by the route, not by a ts-rs type.
//
// The route's JSON is transcript text, so it lives in TanStack only as the Conversation view's own
// poll (see `useConvTail`); it is never logged, never put in a key, a toast or an error message. A
// fetch that cannot be answered (a network error, a 5xx, a 400, an old runner, a malformed body) is
// not an error for the UI: it is the closed answer `tail-unavailable`, and the view keeps today's
// capture-only behaviour.

import type { Turn } from "./generated/Turn";
import { currentDaemonBase } from "./base";
import { TERMINAL_INTENT_HEADER, TERMINAL_INTENT_VALUE } from "./terms";

export const CONV_TAIL_SCHEMA = "kb-conv-tail/1";

/** The closed `reason` set of an unavailable answer. */
export type TailReason = "unbound" | "unsupported-harness" | "not-found" | "tail-unavailable";

const REASONS: readonly string[] = ["unbound", "unsupported-harness", "not-found", "tail-unavailable"];

/** A `/view` turn plus the two marks the tail adds. */
export type TailTurnWire = Turn & {
  /** The turn is still being written: the same id, closed, comes back on a later poll. */
  provisional: boolean;
  /** The id derives from a record uuid, so it equals the id the turn has in a capture. */
  stable: boolean;
};

/**
 * The message an omp session is writing now, in no transcript yet. The daemon scrubs it as a whole and
 * holds back a last word that could be half of a secret.
 */
export interface TailWriting {
  /** Seconds since the message began, when the answer was made. */
  secs: number;
  blocks: readonly WritingBlock[];
  /** The message is longer than what is sent of it. */
  cut: boolean;
}

export interface WritingBlock {
  kind: "text" | "thinking";
  text: string;
}

/** The wire body (`kb-conv-tail/1`). */
export interface TailBody {
  schema: string;
  available: boolean;
  reason?: TailReason;
  session_id?: string;
  turns: TailTurnWire[];
  /** The turns of the daemon's window that the conversation went back from, sent or not. Absent = none. */
  rewound_turns?: string[];
  /** The oldest turn `rewound_turns` speaks for; absent when the transcript does not tell. */
  judged_from?: string;
  capture_newest_turn_id: string | null;
  next_from: number;
  size: number;
  gap: boolean;
  /** What the caller now holds; absent from a daemon that predates it. */
  cursor?: string;
  /** Asked with a cursor: no turn changed and none is sent. */
  unchanged?: boolean;
  /** Asked with a cursor: only the turns closed since and the open one. */
  delta?: boolean;
  as_of_unix: number;
  /** When the newest entry, and the newest one of the agent, were written; absent from an older daemon. */
  last_entry_unix?: number;
  last_answer_unix?: number;
  /** Also with `not-found`: omp makes the transcript with the first answer. */
  writing?: { secs: number; blocks: WritingBlock[]; cut?: boolean };
}

/** The answer as the SPA holds it: camel-cased, closed, and tagged with the request's own `after`. */
export interface TailResult {
  available: boolean;
  reason?: TailReason;
  sessionId: string | null;
  turns: TailTurnWire[];
  /** The turns the conversation went back from. */
  left?: readonly string[];
  /** From this turn on `left` is all there is, whatever a capture said. */
  judgedFrom?: string;
  captureNewestTurnId: string | null;
  nextFrom: number;
  size: number;
  gap: boolean;
  asOfUnix: number;
  /**
   * The `after` this answer was asked with (null = none held). The route does not echo it, so the
   * merge uses it to tell an answer that predates a capture from a current one.
   */
  requestedAfter: string | null;
  lastEntryUnix?: number;
  lastAnswerUnix?: number;
  writing?: TailWriting;
}

/** One poll's answer: complete, unless `part` says it only continues what the sent cursor names. */
export interface TailAnswer extends TailResult {
  cursor?: string;
  part?: "unchanged" | "delta";
}

/** The closed answer for everything that is not a usable tail. */
export function unavailableTail(requestedAfter: string | null, reason: TailReason = "tail-unavailable"): TailResult {
  return {
    available: false,
    reason,
    sessionId: null,
    turns: [],
    captureNewestTurnId: null,
    nextFrom: 0,
    size: 0,
    gap: false,
    asOfUnix: 0,
    requestedAfter,
  };
}

function isTurnList(v: unknown): v is TailTurnWire[] {
  return (
    Array.isArray(v) &&
    v.every(
      (t) =>
        typeof t === "object" &&
        t !== null &&
        typeof (t as TailTurnWire).id === "string" &&
        typeof (t as TailTurnWire).provisional === "boolean" &&
        typeof (t as TailTurnWire).stable === "boolean" &&
        Array.isArray((t as TailTurnWire).items),
    )
  );
}

/** The `writing` field; one that is off its shape is left out and spoils nothing else. */
function parseWriting(v: unknown): { writing?: TailWriting } {
  const w = v as TailBody["writing"] | null;
  if (typeof w !== "object" || w === null || typeof w.secs !== "number" || !Array.isArray(w.blocks)) return {};
  const ok = w.blocks.every((b) => typeof b === "object" && b !== null && (b.kind === "text" || b.kind === "thinking") && typeof b.text === "string");
  return ok && w.blocks.length > 0 ? { writing: { secs: w.secs, blocks: w.blocks, cut: w.cut === true } } : {};
}

/** Parse a body; anything off-contract is `tail-unavailable` (never a throw). */
export function parseTail(body: unknown, requestedAfter: string | null): TailAnswer {
  const b = body as Partial<TailBody> | null;
  if (!b || typeof b !== "object" || b.schema !== CONV_TAIL_SCHEMA || typeof b.available !== "boolean") {
    return unavailableTail(requestedAfter);
  }
  const sessionId = typeof b.session_id === "string" ? b.session_id : null;
  if (!b.available) {
    const reason = REASONS.includes(b.reason as string) ? (b.reason as TailReason) : "tail-unavailable";
    return { ...unavailableTail(requestedAfter, reason), sessionId, ...parseWriting(b.writing) };
  }
  if (!isTurnList(b.turns) || typeof b.as_of_unix !== "number") return unavailableTail(requestedAfter);
  return {
    available: true,
    sessionId,
    turns: b.turns,
    ...(Array.isArray(b.rewound_turns) && b.rewound_turns.length > 0 ? { left: b.rewound_turns.filter((id) => typeof id === "string") } : {}),
    ...(typeof b.judged_from === "string" ? { judgedFrom: b.judged_from } : {}),
    captureNewestTurnId: typeof b.capture_newest_turn_id === "string" ? b.capture_newest_turn_id : null,
    nextFrom: typeof b.next_from === "number" ? b.next_from : 0,
    size: typeof b.size === "number" ? b.size : 0,
    gap: b.gap === true,
    asOfUnix: b.as_of_unix,
    requestedAfter,
    ...(typeof b.last_entry_unix === "number" ? { lastEntryUnix: b.last_entry_unix } : {}),
    ...(typeof b.last_answer_unix === "number" ? { lastAnswerUnix: b.last_answer_unix } : {}),
    ...parseWriting(b.writing),
    ...(typeof b.cursor === "string" ? { cursor: b.cursor } : {}),
    ...(b.unchanged === true ? { part: "unchanged" as const } : b.delta === true ? { part: "delta" as const } : {}),
  };
}

/**
 * One poll. `after` is the newest non-sidechain turn id the client holds from a capture (always sent
 * when held: the server's own default only works on a view-cache hit); `from` is the previous answer's
 * `next_from` (advisory); `cursor` is the previous answer's own, sent only when it carried one (a
 * daemon that does not know the parameter refuses it). Never throws.
 */
export async function fetchConvTail(
  termId: string,
  after: string | null,
  from: number | undefined,
  signal?: AbortSignal,
  cursor?: string,
): Promise<TailAnswer> {
  const qs = new URLSearchParams();
  if (after) qs.set("after", after);
  if (from !== undefined) qs.set("from", String(from));
  if (cursor !== undefined) qs.set("cursor", cursor);
  const q = qs.toString();
  try {
    const res = await fetch(
      `${currentDaemonBase()}/api/terms/${encodeURIComponent(termId)}/conversation/tail${q ? `?${q}` : ""}`,
      {
        headers: { Accept: "application/json", [TERMINAL_INTENT_HEADER]: TERMINAL_INTENT_VALUE },
        cache: "no-store",
        ...(signal ? { signal } : {}),
      },
    );
    if (!res.ok) return unavailableTail(after);
    return parseTail(await res.json(), after);
  } catch {
    return unavailableTail(after);
  }
}
