// A synthetic captured conversation (`GET /api/sessions/{sid}/view`) and the live tail behind it
// (`GET /api/terms/{id}/conversation/tail`). Every turn starts with a marker a scenario can look for.

const PARAGRAPH =
  "The change keeps the old reader path for files that were written before it and rewrites them on the next save. ";

const turnId = (prefix, n) => `t-${prefix}${String(n).padStart(11, "0")}`;

export const turnMarker = (n) => `turn-${n}:`;
export const tailMarker = (n) => `tail-${n}:`;

function body(marker, n) {
  const parts = [`${marker} ${PARAGRAPH.repeat(1 + (n % 3))}`];
  if (n % 4 === 1) parts.push("- read the manifest\n- wrote the target\n- ran the checks");
  if (n % 5 === 2) parts.push("```rust\nfn main() {\n    let total: usize = parts.iter().map(|p| p.len()).sum();\n}\n```");
  parts.push(PARAGRAPH);
  return parts.join("\n\n");
}

const turn = (id, ordinal, role, text) => ({
  id,
  ordinal,
  role,
  ts: null,
  sidechain: false,
  agent_id: null,
  items: [{ item: "Prose", text }],
  raw_lines: [],
});

/** One prompt and the `total - 1` answers it led to. */
export class Capture {
  constructor(sid, total) {
    this.sid = sid;
    this.gen = `${Math.floor(Date.now() / 1000) - 30}-${total}`;
    this.turns = Array.from({ length: total }, (_, n) =>
      n === 0
        ? turn(turnId("a", 0), 0, "human", `${turnMarker(0)} go through every file of the crate and fix what you find`)
        : turn(turnId("a", n), n, "assistant", body(turnMarker(n), n)),
    );
  }

  get newest() {
    return this.turns.length - 1;
  }

  /** `query`: the request's URLSearchParams. The windows are the daemon's: a tail count, `A..B`, or `all`. */
  view(query) {
    const fields = (query.get("fields") ?? "").split(",");
    const spec = query.get("turns") ?? "40";
    const range = /^(\d+)\.\.(\d+)$/.exec(spec);
    let picked = this.turns;
    if (range) picked = this.turns.filter((t) => t.ordinal >= Number(range[1]) && t.ordinal <= Number(range[2]));
    else if (/^\d+$/.test(spec)) picked = this.turns.slice(Math.max(0, this.turns.length - Number(spec)));
    const out = {
      grammar: "session-view/1",
      session_id: this.sid,
      kb: "sessions",
      artifact_id: "synthetic",
      turns_total: this.turns.length,
      turns_returned: picked.length,
    };
    if (fields.includes("turns")) out.turns = picked;
    if (fields.includes("subagents")) out.subagents = [];
    if (fields.includes("conversation")) {
      out.conversation = {
        schema: "conversation/1",
        total: 0,
        from: null,
        next_cursor: null,
        capture_gen: this.gen,
        unchanged: query.get("conv_gen") === this.gen,
        rows: [],
      };
    }
    return out;
  }
}

/**
 * The live tail: `held` closed turns and one that is still being written. It moves with the number
 * of polls answered and not with the clock, so both bundles are served exactly the same story:
 * every second poll the open turn has grown, and every third growth closes it.
 *
 * It answers as a daemon that knows the cursor does. A page that sends no cursor gets everything,
 * which is what an older page and an older daemon do.
 */
export class LiveTail {
  constructor(sid, held) {
    this.sid = sid;
    this.held = held;
    this.polls = 0;
  }

  at(step) {
    return { closed: this.held + Math.floor(step / 3), parts: 1 + (step % 3) };
  }

  /** The marker of the turn being written, as of the last answer. */
  get marker() {
    return tailMarker(this.at(Math.floor(Math.max(0, this.polls - 1) / 2)).closed);
  }

  tail(query) {
    const step = Math.floor(this.polls / 2);
    this.polls += 1;
    const { closed, parts } = this.at(step);
    const known = /^s(\d+)$/.exec(query.get("cursor") ?? "");
    const before = known ? Number(known[1]) : null;
    const answer = {
      schema: "kb-conv-tail/1",
      available: true,
      session_id: this.sid,
      turns: [],
      capture_newest_turn_id: null,
      next_from: 0,
      size: 0,
      gap: false,
      cursor: `s${step}`,
      as_of_unix: Math.floor(Date.now() / 1000),
    };
    if (before === step) return { ...answer, unchanged: true };
    const first = before === null ? 0 : this.at(before).closed;
    for (let n = first; n < closed; n += 1) answer.turns.push(this.turn(n, 3, false));
    answer.turns.push(this.turn(closed, parts, true));
    return before === null ? answer : { ...answer, delta: true };
  }

  turn(n, parts, provisional) {
    const text = `${tailMarker(n)} ${PARAGRAPH.repeat(2)}\n\n${Array.from({ length: parts }, () => PARAGRAPH.repeat(2)).join("\n\n")}`;
    return { ...turn(turnId("b", n), n, "assistant", text), provisional, stable: true };
  }
}
