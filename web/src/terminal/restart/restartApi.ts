// The client of `/api/terms/restart` (terminal tier): what the last restart of the machine closed, one row in full,
// and the presses. The shapes are the daemon's generated types. The decoders are total: a word this build does not
// know is left out, and a row whose step it does not know is not shown.

import { currentDaemonBase } from "../../api/base";
import { isRecord, num, oneOf, str } from "../../api/decode";
import type { TermRestart } from "../../api/generated/TermRestart";
import type { TermRestartDetails } from "../../api/generated/TermRestartDetails";
import type { TermRestartLine } from "../../api/generated/TermRestartLine";
import type { TermRestartPress } from "../../api/generated/TermRestartPress";
import type { TermRestartRow } from "../../api/generated/TermRestartRow";
import type { TermRestartStep } from "../../api/generated/TermRestartStep";
import type { TermRestartWas } from "../../api/generated/TermRestartWas";
import type { TermRestartWhy } from "../../api/generated/TermRestartWhy";
import { TERMINAL_INTENT_HEADER, TERMINAL_INTENT_VALUE, termsError } from "../../api/terms";

const STEPS: readonly TermRestartStep[] = ["closed", "queued", "opening", "open", "failed"];
const WAS: readonly TermRestartWas[] = ["asked", "working", "command", "finished"];
const WHY: readonly TermRestartWhy[] = ["folder", "session", "program", "elsewhere", "ended", "other"];

function decodeLine(raw: unknown): TermRestartLine | undefined {
  if (!isRecord(raw)) return undefined;
  const text = str(raw.text) ?? "";
  const kind = oneOf(raw.kind, ["asks", "tool", "command", "said"] as const);
  if (kind === "tool") {
    const tool = str(raw.tool);
    return tool === null ? undefined : { kind, tool, text };
  }
  return kind === null || text === "" ? undefined : { kind, text };
}

function decodeRow(raw: unknown): TermRestartRow | null {
  if (!isRecord(raw)) return null;
  const id = str(raw.id);
  const step = oneOf(raw.step, STEPS);
  if (id === null || step === null) return null;
  return {
    id,
    step,
    why: step === "failed" ? (oneOf(raw.why, WHY) ?? "other") : undefined,
    was: oneOf(raw.was, WAS) ?? undefined,
    since_unix: num(raw.since_unix) ?? undefined,
    told: oneOf(raw.told, ["queued", "sending", "sent", "unsure"] as const) ?? undefined,
    went_on: raw.went_on === true,
    go_on: raw.go_on === true,
    line: decodeLine(raw.line),
  };
}

export function decodeRestart(raw: unknown): TermRestart | null {
  if (!isRecord(raw)) return null;
  const rev = num(raw.rev);
  if (rev === null) return null;
  const said: TermRestart = { rev, auto: raw.auto === true, alone: raw.alone === true };
  const r = raw.round;
  if (!isRecord(r)) return said;
  const run = isRecord(r.run) ? { n: num(r.run.n), of: num(r.run.of) } : null;
  said.round = {
    started_unix: num(r.started_unix) ?? undefined,
    stopped_unix: num(r.stopped_unix) ?? undefined,
    logout: r.logout === true,
    seen_unix: num(r.seen_unix) ?? 0,
    mem_bytes: num(r.mem_bytes) ?? undefined,
    hold: oneOf(r.hold, ["unfinished", "crashed"] as const) ?? undefined,
    low: r.low === true,
    run: run !== null && run.n !== null && run.of !== null ? { n: run.n, of: run.of } : undefined,
    rows: (Array.isArray(r.rows) ? r.rows : []).map(decodeRow).filter((x) => x !== null),
  };
  return said;
}

const strings = (raw: unknown): string[] => (Array.isArray(raw) ? raw.filter((x): x is string => typeof x === "string") : []);

export function decodeDetails(raw: unknown): TermRestartDetails | null {
  if (!isRecord(raw)) return null;
  const id = str(raw.id);
  if (id === null) return null;
  const tool = isRecord(raw.tool) ? str(raw.tool.tool) : null;
  return {
    id,
    questions: (Array.isArray(raw.questions) ? raw.questions : []).flatMap((q) => {
      const text = isRecord(q) ? str(q.text) : null;
      return isRecord(q) && text !== null ? [{ text, choices: strings(q.choices) }] : [];
    }),
    prompt: str(raw.prompt) ?? undefined,
    prompt_unix: num(raw.prompt_unix) ?? undefined,
    answer: str(raw.answer) ?? undefined,
    tool: isRecord(raw.tool) && tool !== null ? { tool, text: str(raw.tool.text) ?? "" } : undefined,
    command: str(raw.command) ?? undefined,
    helpers: strings(raw.helpers),
    files: num(raw.files) ?? 0,
    branch: str(raw.branch) ?? undefined,
    changed: num(raw.changed) ?? undefined,
    saved_unix: num(raw.saved_unix) ?? undefined,
    started_unix: num(raw.started_unix) ?? undefined,
    session_id: str(raw.session_id) ?? undefined,
  };
}

async function ask(path: string, init: RequestInit = {}): Promise<Response> {
  return fetch(`${currentDaemonBase()}/api/terms/restart${path}`, {
    ...init,
    headers: {
      Accept: "application/json",
      [TERMINAL_INTENT_HEADER]: TERMINAL_INTENT_VALUE,
      ...(init.body === undefined ? {} : { "Content-Type": "application/json" }),
    },
    cache: "no-store",
  });
}

/** Null: this daemon knows no such thing (an older one, or terminals are off). */
export async function fetchRestart(signal?: AbortSignal): Promise<TermRestart | null> {
  const res = await ask("", { signal });
  if (res.status === 404 || res.status === 405) return null;
  if (!res.ok) throw await termsError(res);
  return decodeRestart(await res.json());
}

/** One terminal in full. Null: it is not of the last restart any more. */
export async function fetchRestartDetails(id: string, signal?: AbortSignal): Promise<TermRestartDetails | null> {
  const res = await ask(`/${encodeURIComponent(id)}`, { signal });
  if (res.status === 404) return null;
  if (!res.ok) throw await termsError(res);
  return decodeDetails(await res.json());
}

export type RestartAct = "reopen" | "go-on" | "done";

/** One press. Every press answers how things stand now. */
export async function pressRestart(act: RestartAct, body: TermRestartPress = {}): Promise<TermRestart | null> {
  const res = await ask(`/${act}`, { method: "POST", body: JSON.stringify(body) });
  if (!res.ok) throw await termsError(res);
  return decodeRestart(await res.json());
}

/** The switch: after the next restart a page he looks at asks by itself. */
export async function setReopenAlone(on: boolean): Promise<TermRestart | null> {
  const res = await ask("/auto", { method: "PUT", body: JSON.stringify({ on }) });
  if (!res.ok) throw await termsError(res);
  return decodeRestart(await res.json());
}
