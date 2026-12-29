// The Day page as data: which seconds a day has, and what is said about it. Pure: the clock and the
// answer of `GET /api/changes?detail=day` come from outside. Counted and quoted, never scored: the
// daemon ordered projects and conversations by time, and nothing here orders them again.

import type { ChangesChecks, ChangesProject, ChangesResponse, ChangesSession } from "../api/changes";
import type { UsageBySessionReply } from "../api/generated/UsageBySessionReply";
import type { UsageProjectRow } from "../api/generated/UsageProjectRow";
import { GUIDE, usedWords } from "../terminal/limits/whoUsedModel";
import { plainMarkdown } from "./plainMarkdown";
import { launchHarnessLabel } from "./termLaunch";
import { dayBucket, formatHistoryTime, humanizeDuration } from "./time";

/** `YYYY-MM-DD` in the browser's own time zone. */
export type DayKey = string;

/** The one thing a time zone is asked here: when a calendar day begins. */
export type DayStart = (year: number, month: number, day: number) => number;

/** Unix seconds of local midnight, or of the first instant after it where the clocks skip midnight. `month` from 1. */
export const localDayStart: DayStart = (year, month, day) => Math.floor(new Date(year, month - 1, day).getTime() / 1000);

const KEY = /^(\d{4})-(\d{2})-(\d{2})$/;

function parts(key: string): [number, number, number] | null {
  const m = KEY.exec(key);
  return m ? [Number(m[1]), Number(m[2]), Number(m[3])] : null;
}

/** The numbers of a key that is one. */
const partsOf = (key: DayKey): [number, number, number] => parts(key) ?? [1970, 1, 1];

/** The calendar alone, so no clock change can bend it. */
const utcOf = (y: number, m: number, d: number): Date => new Date(Date.UTC(y, m - 1, d));

/** A day of the address bar; null when it is not one ("2026-02-30", "today", nothing). */
export function parseDay(raw: string | null): DayKey | null {
  const p = raw === null ? null : parts(raw);
  if (p === null || p[0] < 1970) return null;
  return utcOf(...p).toISOString().slice(0, 10) === raw ? raw : null;
}

export function shiftDay(key: DayKey, days: number): DayKey {
  const [y, m, d] = partsOf(key);
  return utcOf(y, m, d + days)
    .toISOString()
    .slice(0, 10);
}

export const todayKey = (nowMs: number): DayKey => dayBucket(Math.floor(nowMs / 1000));

/** The first second of the day and the first of the next: 23 or 25 hours apart when the clocks change. */
export function dayWindow(key: DayKey, start: DayStart = localDayStart): { since: number; until: number } {
  const at = (k: DayKey): number => start(...partsOf(k));
  return { since: at(key), until: at(shiftDay(key, 1)) };
}

export const dayHref = (key: DayKey, today: DayKey): string => (key === today ? "/day" : `/day?d=${key}`);

/** "Saturday, 26 December 2026" in the reader's language. */
export function longDay(key: DayKey, locale?: string): string {
  const [y, m, d] = partsOf(key);
  return utcOf(y, m, d).toLocaleDateString(locale, {
    weekday: "long",
    day: "numeric",
    month: "long",
    year: "numeric",
    timeZone: "UTC",
  });
}

/** "Today", "Yesterday", or nothing for the days that have only their date. */
export function nearDay(key: DayKey, today: DayKey): string | null {
  if (key === today) return "Today";
  return key === shiftDay(today, -1) ? "Yesterday" : null;
}

export const plural = (n: number, one: string, many = `${one}s`): string => `${n} ${n === 1 ? one : many}`;

/** "12m at work", "at most 12m at work", null when nothing was counted. */
export function workWords(v: { active_secs?: number; active_is_most?: boolean }): string | null {
  const span = humanizeDuration((v.active_secs ?? 0) * 1000);
  return span === "" ? null : `${v.active_is_most === true ? "at most " : ""}${span} at work`;
}

/** "3 checks passed", "2 checks passed, 1 failed"; null when none ran. */
export function checkWords(c: ChangesChecks | undefined): string | null {
  if (c === undefined) return null;
  const said = (
    [
      [c.passed, "passed"],
      [c.failed, "failed"],
      [c.unknown, "without a clear end"],
    ] as const
  ).filter(([n]) => n > 0);
  if (said.length === 0) return null;
  return said.map(([n, word], i) => (i === 0 ? `${plural(n, "check")} ${word}` : `${n} ${word}`)).join(", ");
}

export const waitingCount = (p: ChangesProject): number => (p.waiting ? p.waiting.asks_total + p.waiting.sessions.length : 0);

/** Open from the start: something failed or waits. */
export const wantsLook = (p: ChangesProject): boolean => (p.checks?.failed ?? 0) > 0 || waitingCount(p) > 0;

/** The line under the date. Nothing is said with a zero. */
export function headline(resp: ChangesResponse): string {
  const t = resp.totals;
  if (t === undefined) return "";
  return [
    t.projects > 0 ? plural(t.projects, "project") : null,
    t.conversations > 0 ? plural(t.conversations, "conversation") : null,
    t.commits > 0 ? plural(t.commits, "commit") : null,
    checkWords(t.checks),
    workWords(t),
    t.waiting > 0 ? `${t.waiting} waiting for you` : null,
  ]
    .filter((w) => w !== null)
    .join(" · ");
}

/** What one project did, beside its name. */
export function projectFacts(p: ChangesProject): string[] {
  const written = p.written ? p.written.memories + p.written.documents : 0;
  return [
    p.sessions_total > 0 ? plural(p.sessions_total, "conversation") : null,
    p.commit_count > 0 ? plural(p.commit_count, "commit") : null,
    checkWords(p.checks),
    workWords(p),
    written > 0 ? `${written} written down` : null,
  ].filter((w) => w !== null);
}

export function writtenWords(w: { memories: number; documents: number }): string {
  return [
    w.memories > 0 ? plural(w.memories, "memory", "memories") : null,
    w.documents > 0 ? plural(w.documents, "document") : null,
  ]
    .filter((x) => x !== null)
    .join(", ");
}

/** Posts of the day on the project's slate, the retracted ones too. */
export function slatePosts(p: ChangesProject): number {
  return p.slate ? p.slate.posts_total + p.slate.other_total + p.slate.retracted_total : 0;
}

/** "3 more conversations, with 5 commits"; null when every one is listed. */
export function moreConversations(p: ChangesProject): string | null {
  const more = p.sessions_total - p.sessions.length;
  if (more <= 0) return null;
  const commits = p.commit_count - p.sessions.reduce((n, s) => n + s.commits_total, 0);
  return `${plural(more, "more conversation")}${commits > 0 ? `, with ${plural(commits, "commit")}` : ""}`;
}

/** The small facts of one conversation. When it ran is said by the clock only where the day holds both ends. */
export function sessionFacts(s: ChangesSession): string[] {
  const clock = (at: number): string => formatHistoryTime(at, "hhmm-only");
  const from = s.started_before_since ? "began before this day" : `from ${clock(s.started_at)}`;
  const to = s.went_on === true ? "went on after this day" : `until ${clock(s.ended_at)}`;
  return [launchHarnessLabel(s.harness), `${from}, ${to}`, workWords(s), checkWords(s.checks)].filter((w) => w !== null);
}

export const closingWords = (s: ChangesSession): string => plainMarkdown(s.closing ?? "");

const LANES: Readonly<Record<string, string>> = {
  sessions: "the conversations",
  commits: "the commits",
  written: "what was written down",
};

/** What is missing from the page, one sentence each. */
export function leftOut(resp: ChangesResponse): string[] {
  const out = (resp.degraded ?? []).map((d) => `kb could not read ${LANES[d.lane] ?? d.lane} of ${d.kb}.`);
  const slates = resp.slates_skipped ?? [];
  if (slates.length > 0) out.push(`kb could not read ${slates.length === 1 ? "the slate" : "the slates"} ${slates.join(", ")}.`);
  if (resp.sessions_scan_capped) out.push("There are more conversations than kb reads at once. The latest are here.");
  const projects = resp.projects_total - resp.projects.length;
  if (projects > 0) out.push(`${plural(projects, "more project")} not shown. The sums count them too.`);
  const trivial = resp.trivial_sessions_hidden;
  if (trivial > 0) out.push(`${plural(trivial, "conversation")} without real work left out.`);
  return out;
}

/** Said wherever commits are listed: the daemon has no time of them. */
export const COMMIT_NOTE =
  "Commits stand under the conversation that recorded them. kb does not know when they were made: a conversation that began before this day, or went on after it, can list commits of another day.";

/** What each project used, by its id. Empty while nothing is known. */
export function planByProject(reply: UsageBySessionReply | null | undefined): ReadonlyMap<string, UsageProjectRow> {
  return new Map((reply?.projects ?? []).filter((p) => p.tokens.total > 0).map((p) => [p.project, p]));
}

export const planWords = (row: UsageProjectRow): string => usedWords(row.tokens, row.share_pct);

/** What to say below the page about the figures of the plan; null when it shows none. */
export function planNote(reply: UsageBySessionReply | null | undefined): string | null {
  if (!reply || reply.tokens.total === 0) return null;
  const gaps = reply.not_covered;
  const some = gaps.waiting > 0 || gaps.no_figures.length > 0 || gaps.older_left_out || gaps.unread > 0;
  const agents = gaps.workflow_agents_since !== null || gaps.workflow_agents_waiting > 0;
  const said = [GUIDE];
  if (some) said.push("Some conversations have no figures.");
  if (agents) said.push("Some agents of workflows are not counted.");
  return said.join(" ");
}

const list = (lines: string[], title: string, items: string[]): void => {
  if (items.length === 0) return;
  lines.push("", `${title}:`, "", ...items);
};

/** The day as Markdown to paste somewhere: the page's words, in the page's order, without its links. */
export function dayMarkdown(
  resp: ChangesResponse,
  key: DayKey,
  plan: ReadonlyMap<string, UsageProjectRow> = new Map(),
  locale?: string,
): string {
  const lines = [`# ${longDay(key, locale)}`, "", resp.projects.length === 0 ? "Nothing recorded." : headline(resp)];
  for (const p of resp.projects) {
    const used = plan.get(p.project);
    const facts = [...projectFacts(p), ...(used ? [planWords(used)] : [])];
    lines.push("", `## ${p.label}`);
    if (facts.length > 0) lines.push("", facts.join(" · "));
    const asks = p.waiting?.asks ?? [];
    const waiting = [
      ...(p.waiting?.sessions ?? []).map((b) => `- ${b.name}: ${b.question ?? "needs an answer"}`),
      ...asks.map((a) => `- ${a.line} (${a.who}, slate ${a.slug} #${a.seq})`),
    ];
    const moreAsks = (p.waiting?.asks_total ?? 0) - asks.length;
    if (moreAsks > 0) waiting.push(`- ${plural(moreAsks, "more question")}`);
    list(lines, "Waiting for you", waiting);

    const talks = p.sessions.flatMap((s) => {
      const closing = closingWords(s);
      const open = s.blocked === true ? ", waits for you" : s.live !== undefined ? ", still open" : "";
      const more = s.commits_total - s.commits.length;
      return [
        `- **${s.display_name}** (${[...(s.worktree ? [s.worktree] : []), ...sessionFacts(s)].join(", ")}${open})${closing === "" ? "" : `: ${closing}`}`,
        ...s.commits.map((c) => `  - ${c.sha ? `\`${c.sha.slice(0, 7)}\` ` : ""}${c.subject ?? ""}`.trimEnd()),
        ...(more > 0 ? [`  - ${plural(more, "more commit")}`] : []),
      ];
    });
    const moreTalks = moreConversations(p);
    if (moreTalks !== null) talks.push(`- ${moreTalks}`);
    list(lines, "Conversations", talks);

    if (p.written) {
      const items = p.written.items.map((i) => `- ${i.title}`);
      const more = p.written.memories + p.written.documents - items.length;
      if (more > 0) items.push(`- ${more} more`);
      list(lines, `Written down, ${writtenWords(p.written)}`, items);
    }
    if (slatePosts(p) > 0) lines.push("", `${plural(slatePosts(p), "post")} on the slate.`);
  }
  const notes = [...((resp.totals?.commits ?? 0) > 0 ? [COMMIT_NOTE] : []), ...leftOut(resp)];
  for (const n of notes) lines.push("", n);
  return `${lines.join("\n")}\n`;
}
