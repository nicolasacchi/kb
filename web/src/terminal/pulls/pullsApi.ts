// The pull requests the agents in the terminals opened, from two daemons. kb knows which session opened which
// (`GET /api/term-pulls`, crates/kb-server/src/terminal/pulls.rs); kb-code asks GitHub how each stands
// (`GET /api/pulls`, crates/kb-code-server/src/pull_status.rs). kb never calls kb-code, so the page asks both, the
// second one through the cross-origin client of the doc lens. Its types are written by hand, as those are.

import { currentDaemonBase } from "../../api/base";
import { getCrossOrigin, trimBase } from "../../api/doclens";
import type { TermMergeAsked } from "../../api/generated/TermMergeAsked";
import type { TermPull } from "../../api/generated/TermPull";
import type { TermPulls } from "../../api/generated/TermPulls";
import { TERMINAL_INTENT_HEADER, TERMINAL_INTENT_VALUE, TermsApiError, termsError } from "../../api/terms";

export interface PullChecks {
  passed: number;
  failed: number;
  running: number;
  /** The first few that failed. */
  failed_names: string[];
}

export interface PullStanding {
  repo: string;
  number: number;
  title: string;
  state: "open" | "merged" | "closed";
  draft: boolean;
  updated_at: string;
  /** Of an open one, when they could be read. */
  checks?: PullChecks;
}

interface PullsReply {
  schema: "kbc-pulls/1";
  pulls: PullStanding[];
}

/** A capture that landed (`session.captured`) invalidates it: that is when a new one is known. */
export const TERM_PULLS_KEY = ["term", "pulls"] as const;

/** kb-code takes so many in one request. */
export const MAX_ASKED = 60;

export const pullKey = (p: TermPull): string => `${p.repo.toLowerCase()}/${p.number}`;

export async function fetchTermPulls(signal?: AbortSignal): Promise<TermPulls> {
  const headers = { Accept: "application/json", [TERMINAL_INTENT_HEADER]: TERMINAL_INTENT_VALUE };
  const res = await fetch(`${currentDaemonBase()}/api/term-pulls`, { headers, signal });
  if (!res.ok) throw await termsError(res);
  const body = (await res.json().catch(() => null)) as TermPulls | null;
  if (body === null || !Array.isArray(body.sessions)) throw new TermsApiError(502, null, "bad reply to the pull requests");
  return body;
}

/** The agent of `session` was told to merge `pull`: the daemon tells the operator's devices when it did. */
export async function noteMergeAsked(session: string, pull: TermPull): Promise<void> {
  const body: TermMergeAsked = { session, repo: pull.repo, number: pull.number };
  const res = await fetch(`${currentDaemonBase()}/api/term-pulls/merge`, {
    method: "POST",
    headers: { "Content-Type": "application/json", [TERMINAL_INTENT_HEADER]: TERMINAL_INTENT_VALUE },
    body: JSON.stringify(body),
  });
  if (!res.ok) throw await termsError(res);
}

/**
 * How `pulls` stand, by `pullKey`, as far as any of `codeUrls` can tell. One that no kb-code can read is left out. It
 * fails only when none of them answered.
 */
export async function fetchStandings(
  codeUrls: readonly string[],
  pulls: readonly TermPull[],
  signal?: AbortSignal,
): Promise<ReadonlyMap<string, PullStanding>> {
  const q = new URLSearchParams({ prs: pulls.slice(0, MAX_ASKED).map((p) => `${p.repo}/${p.number}`).join(",") });
  const answers = await Promise.allSettled(
    codeUrls.map((url) => getCrossOrigin<PullsReply>(`${trimBase(url)}/api/pulls?${q}`, signal)),
  );
  const known = new Map<string, PullStanding>();
  let failed: unknown;
  let answered = false;
  for (const a of answers) {
    if (a.status === "rejected") {
      failed ??= a.reason;
      continue;
    }
    answered = true;
    for (const p of Array.isArray(a.value.pulls) ? a.value.pulls : []) if (!known.has(pullKey(p))) known.set(pullKey(p), p);
  }
  if (!answered) throw failed;
  return known;
}
