// The Worklog as data: which seconds its days have, and what is said about them. Pure: the clock and the
// answer of `GET /api/changes?detail=day&fold=short` come from outside. Counted and quoted, never scored:
// the daemon ordered projects and conversations by time, and nothing here orders them again.

import type { ChangesChecks, ChangesProject, ChangesResponse, ChangesSession, ChangesShortRuns } from "../api/changes";
import type { UsageBySessionReply } from "../api/generated/UsageBySessionReply";
import type { UsageProjectRow } from "../api/generated/UsageProjectRow";
import { foldFamilies, originWords } from "./sessionWays";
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

/**
 * The first second of the first of `days` calendar days that end with `last`, and the first second after `last`. The
 * calendar counts the days: a week with a change of the clocks has an hour less, or one more.
 */
export function dayWindow(last: DayKey, days = 1, start: DayStart = localDayStart): { since: number; until: number } {
  const at = (k: DayKey): number => start(...partsOf(k));
  return { since: at(firstDay(last, days)), until: at(shiftDay(last, 1)) };
}

export const firstDay = (last: DayKey, days: number): DayKey => shiftDay(last, 1 - days);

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

const dateWords = (key: DayKey, opts: Intl.DateTimeFormatOptions, locale: string): string =>
  utcOf(...partsOf(key)).toLocaleDateString(locale, { ...opts, timeZone: "UTC" });

/**
 * The line under the title. In the language of the sentence around the dates, not the reader's: half a sentence in
 * another one reads worse than a date that is plain in both. The year only where it is not this one.
 */
export function whatWasDone(last: DayKey, days: number, today: DayKey, locale = "en-US"): string {
  if (days === 1) {
    if (last === today) return "What was done today";
    const year = last.slice(0, 4) === today.slice(0, 4) ? {} : ({ year: "numeric" } as const);
    return `What was done on ${dateWords(last, { weekday: "long", month: "long", day: "numeric", ...year }, locale)}`;
  }
  const first = firstDay(last, days);
  const year = first.slice(0, 4) === today.slice(0, 4) && last.slice(0, 4) === today.slice(0, 4) ? {} : ({ year: "numeric" } as const);
  const short = (k: DayKey): string => dateWords(k, { month: "short", day: "numeric", ...year }, locale);
  return `What was done, ${short(first)} to ${short(last)}`;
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

/** The sums of the days, for the copied text. Nothing is said with a zero. */
export function headline(resp: ChangesResponse): string {
  const t = resp.totals;
  if (t === undefined) return "";
  const talks = resp.projects.reduce((n, p) => n - folded(p), t.conversations);
  return [
    t.projects > 0 ? plural(t.projects, "project") : null,
    talks > 0 ? plural(talks, "conversation") : null,
    t.commits > 0 ? plural(t.commits, "commit") : null,
    checkWords(t.checks),
    workWords(t),
  ]
    .filter((w) => w !== null)
    .join(" · ");
}

/** What one project did, for the copied text. */
export function projectFacts(p: ChangesProject): string[] {
  const written = p.written ? p.written.memories + p.written.documents : 0;
  return [
    p.sessions_total > 0 ? plural(p.sessions_total - folded(p), "conversation") : null,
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

/** The conversations of a project without its short runs. */
export const talksOf = (p: ChangesProject): number => p.talks_total ?? p.sessions_total;

/** The ways of one conversation are one: how many of those listed are none of their own. */
const folded = (p: ChangesProject): number => p.sessions.length - foldFamilies(p.sessions).length;
const conversationsOf = (p: ChangesProject): number => talksOf(p) - folded(p);

/** Beside the name of a project: "8 conversations, 31 commits, 5 documents". The commits are all of them. */
export function groupSums(p: ChangesProject): string {
  const docs = p.written?.documents ?? 0;
  return [
    conversationsOf(p) > 0 ? plural(conversationsOf(p), "conversation") : null,
    p.commit_count > 0 ? plural(p.commit_count, "commit") : null,
    docs > 0 ? plural(docs, "document") : null,
  ]
    .filter((w) => w !== null)
    .join(", ");
}

/** "14 short runs, 22 commits". */
export const shortWords = (r: ChangesShortRuns): string =>
  `${plural(r.total, "short run")}${r.commits > 0 ? `, ${plural(r.commits, "commit")}` : ""}`;

/** "3 more conversations"; null when every one is listed. */
export function moreConversations(p: ChangesProject): string | null {
  const more = talksOf(p) - p.sessions.length;
  return more > 0 ? plural(more, "more conversation") : null;
}

const clock = (at: number): string => formatHistoryTime(at, "hhmm-only");

/** "today 13:05", "Tuesday 13:05". A conversation that goes on after the days shown has its end outside of them. */
export function rowTime(s: ChangesSession, today: DayKey, locale = "en-US"): string {
  if (s.went_on === true) return "went on later";
  const day = dayBucket(s.ended_at);
  return `${day === today ? "today" : dateWords(day, { weekday: "long" }, locale)} ${clock(s.ended_at)}`;
}

/** The last line of a row. A check without a clear end and the hours are only in the copied text. */
export function rowFacts(s: ChangesSession, today: DayKey, locale?: string): string[] {
  const failed = s.checks?.failed ?? 0;
  return [
    rowTime(s, today, locale),
    launchHarnessLabel(s.harness),
    s.commits_total > 0 ? plural(s.commits_total, "commit") : null,
    failed > 0 ? `${plural(failed, "check")} failed` : null,
  ].filter((w) => w !== null);
}

export interface CommitLine {
  sha: string | null;
  subject: string;
  session: ChangesSession;
}

/**
 * The commits of a project's conversations as the daemon lists them, how many are of its short runs (the daemon only
 * counts those), and how many of the others it does not list.
 */
export function commitLines(p: ChangesProject): { lines: CommitLine[]; short: number; more: number } {
  const lines = p.sessions.flatMap((session) =>
    session.commits.map((c) => ({ sha: c.sha ?? null, subject: c.subject ?? "No subject recorded", session })),
  );
  const short = p.short_runs?.commits ?? 0;
  return { lines, short, more: Math.max(0, p.commit_count - lines.length - short) };
}

const these = (days: number): string => (days === 1 ? "this day" : "these days");

/** The facts of one conversation in the copied text. When it ran is said by the clock only where the days hold both ends. */
export function sessionFacts(s: ChangesSession, days = 1): string[] {
  const when = (at: number): string => (days === 1 ? clock(at) : `${dayBucket(at)} ${clock(at)}`);
  const from = s.started_before_since ? `began before ${these(days)}` : `from ${when(s.started_at)}`;
  const to = s.went_on === true ? `went on after ${these(days)}` : `until ${when(s.ended_at)}`;
  return [launchHarnessLabel(s.harness), `${from}, ${to}`, workWords(s), checkWords(s.checks)].filter((w) => w !== null);
}

export const closingWords = (s: ChangesSession): string => plainMarkdown(s.closing ?? "");

const LANES: Readonly<Record<string, string>> = {
  sessions: "the conversations",
  commits: "the commits",
  written: "what was written down",
};

/** What could not be read, one sentence each. */
export const unread = (resp: ChangesResponse): string[] =>
  (resp.degraded ?? []).map((d) => `kb could not read ${LANES[d.lane] ?? d.lane} of ${d.kb}.`);

/** What there is and is not shown, one sentence each. */
export function cutShort(resp: ChangesResponse): string[] {
  const out: string[] = [];
  if (resp.sessions_scan_capped) out.push("There are more conversations than kb reads at once. The latest are here.");
  const projects = resp.projects_total - resp.projects.length;
  if (projects > 0) out.push(`${plural(projects, "more project")} not shown.`);
  const trivial = resp.trivial_sessions_hidden;
  if (trivial > 0) out.push(`${plural(trivial, "conversation")} without real work left out.`);
  return out;
}

/** Said wherever commits are listed: the daemon has no time of them. */
export const commitNote = (days: number): string =>
  `Commits stand under the conversation that recorded them. kb does not know when they were made: a conversation that began before ${these(days)}, or went on after, can list commits of another day.`;

/**
 * The answer with one project in it, by its id or by its name; null when it has no such project. The sums of all
 * projects are not in it.
 */
export function onlyProject(resp: ChangesResponse, project: string): ChangesResponse | null {
  const p = resp.projects.find((x) => x.project === project) ?? resp.projects.find((x) => x.label === project);
  if (p === undefined) return null;
  return { ...resp, projects: [p], projects_total: 1, trivial_sessions_hidden: 0, totals: undefined };
}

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

/** The days as Markdown to paste somewhere: the page's order, without its links, with what the page has no room for. */
export function dayMarkdown(
  resp: ChangesResponse,
  last: DayKey,
  days = 1,
  plan: ReadonlyMap<string, UsageProjectRow> = new Map(),
  locale?: string,
): string {
  const title = days === 1 ? longDay(last, locale) : `${longDay(firstDay(last, days), locale)} to ${longDay(last, locale)}`;
  const lines = [`# ${title}`];
  const sums = resp.projects.length === 0 ? "Nothing recorded." : headline(resp);
  if (sums !== "") lines.push("", sums);
  const talk = (s: ChangesSession): string => {
    const closing = closingWords(s);
    const open = s.live !== undefined ? ", still open" : "";
    return `- **${s.display_name}** (${[...(s.worktree ? [s.worktree] : []), ...sessionFacts(s, days), ...(s.origin ? [originWords(s.origin)] : [])].join(", ")}${open})${closing === "" ? "" : `: ${closing}`}`;
  };
  for (const p of resp.projects) {
    const used = plan.get(p.project);
    const facts = [...projectFacts(p), ...(used ? [planWords(used)] : [])];
    lines.push("", `## ${p.label}`);
    if (facts.length > 0) lines.push("", facts.join(" · "));

    const talks = p.sessions.flatMap((s) => {
      const more = s.commits_total - s.commits.length;
      return [
        talk(s),
        ...s.commits.map((c) => `  - ${c.sha ? `\`${c.sha.slice(0, 7)}\` ` : ""}${c.subject ?? ""}`.trimEnd()),
        ...(more > 0 ? [`  - ${plural(more, "more commit")}`] : []),
      ];
    });
    const moreTalks = moreConversations(p);
    if (moreTalks !== null) talks.push(`- ${moreTalks}`);
    list(lines, "Conversations", talks);

    if (p.short_runs) {
      const runs = p.short_runs.sessions.map(talk);
      const more = p.short_runs.total - runs.length;
      if (more > 0) runs.push(`- ${plural(more, "more short run")}`);
      list(lines, shortWords(p.short_runs), runs);
    }

    if (p.written) {
      const items = p.written.items.map((i) => `- ${i.title}`);
      const more = p.written.memories + p.written.documents - items.length;
      if (more > 0) items.push(`- ${more} more`);
      list(lines, `Written down, ${writtenWords(p.written)}`, items);
    }
  }
  const commits = resp.projects.some((p) => p.commit_count > 0);
  for (const n of [...(commits ? [commitNote(days)] : []), ...unread(resp), ...cutShort(resp)]) lines.push("", n);
  return `${lines.join("\n")}\n`;
}
