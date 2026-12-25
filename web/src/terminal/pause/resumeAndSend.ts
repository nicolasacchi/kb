// BPH-S3 — "Resume and send" on the dispatch board, client-orchestrated (design 9.5): resume the paused
// target, wait until it is live AND bound to its session again, then deliver the kept text through the
// ordinary operator send. Never an auto-resume (the operator tapped), never `unknown-target`: if the target
// does not come back in time the text stays on the card and nothing is sent. Dependencies are injected so the
// whole sequence is a plain unit test.

import type { TermRow } from "../../api/terms";
import type { ResumeResult } from "./usePause";

export interface ResumeSendDeps {
  resume: (termId: string) => Promise<ResumeResult | null>;
  listTerms: () => Promise<readonly TermRow[]>;
  send: (to: string, text: string) => Promise<unknown>;
  sleep: (ms: number) => Promise<void>;
  now: () => number;
}

export type ResumeSendOutcome =
  | { ok: true }
  | { ok: false; why: "no-target" | "resume" | "timeout" | "send"; detail?: string };

export const BIND_TIMEOUT_MS = 90_000;
export const BIND_POLL_MS = 2_000;

/** The terminal row a dispatch act points at: its `term_id`, else the row whose session it is. */
export function targetTerm(rows: readonly TermRow[], termId: string | undefined, sid: string | undefined): TermRow | undefined {
  if (termId !== undefined) {
    const byId = rows.find((r) => r.id === termId);
    if (byId !== undefined) return byId;
  }
  if (sid === undefined) return undefined;
  return rows.find((r) => r.session_id === sid || r.ended?.resume.resume_sid === sid);
}

/** Live again and bound to a session (to the expected one, when known). */
function ready(r: TermRow | undefined, sid: string | undefined): boolean {
  if (r === undefined || r.ended !== undefined || r.pane_dead || r.stale) return false;
  const bound = r.session_id ?? null;
  return bound !== null && bound !== "" && (sid === undefined || bound === sid);
}

export async function resumeAndSend(
  deps: ResumeSendDeps,
  act: { termId?: string; sid?: string; text: string },
  opts: { timeoutMs?: number; pollMs?: number } = {},
): Promise<ResumeSendOutcome> {
  const timeout = opts.timeoutMs ?? BIND_TIMEOUT_MS;
  const poll = opts.pollMs ?? BIND_POLL_MS;
  const rows = await deps.listTerms();
  const row = targetTerm(rows, act.termId, act.sid);
  if (row === undefined) return { ok: false, why: "no-target" };
  const sid = act.sid ?? row.ended?.resume.resume_sid ?? row.session_id ?? undefined;
  if (row.ended !== undefined) {
    const r = await deps.resume(row.id);
    // null = a resume for this id is already in flight elsewhere: wait for it like any other.
    if (r !== null && !r.ok) return { ok: false, why: "resume", detail: r.error.message };
  }
  const deadline = deps.now() + timeout;
  for (;;) {
    const cur = targetTerm(await deps.listTerms(), row.id, sid);
    if (ready(cur, sid)) break;
    if (deps.now() >= deadline) return { ok: false, why: "timeout" };
    await deps.sleep(poll);
  }
  const to = sid ?? targetTerm(await deps.listTerms(), row.id, undefined)?.session_id ?? null;
  if (to === null) return { ok: false, why: "no-target" };
  try {
    await deps.send(to, act.text);
  } catch (e) {
    return { ok: false, why: "send", detail: e instanceof Error ? e.message : String(e) };
  }
  return { ok: true };
}
