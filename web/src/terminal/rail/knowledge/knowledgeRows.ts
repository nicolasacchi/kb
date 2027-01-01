// RAILKNOW — pure helpers for the Knowledge tab: what a row says in words, and the lines that go on the prompt.
// No fetching, no React.

import type { KbSummary } from "../../../api/generated/KbSummary";
import type { MemoryAbout } from "../../../api/generated/MemoryAbout";
import type { MemoryReport } from "../../../api/generated/MemoryReport";
import type { MemoryVerdict } from "../../../api/generated/MemoryVerdict";
import type { RecallHit } from "../../../api/generated/RecallHit";
import type { SessionMemoryHit } from "../../../api/generated/SessionMemoryHit";
import type { SessionRecallHit } from "../../../api/generated/SessionRecallHit";
import type { SetAsideMemory } from "../../../api/generated/SetAsideMemory";
import { artifactHref } from "../../../lib/artifactHref";
import { projectName } from "../../../lib/memoryWords";
import { launchHarnessLabel } from "../../../lib/termLaunch";
import { slugify } from "./knowledgeWrite";

/** The most characters one pasted reference may carry. */
export const REF_MAX = 400;
/** The most characters of the line that asks the agent for a correction. */
export const ASK_MAX = 700;
const ASK_TITLE = 60;
const MINUTE = 60;
const HOUR = 3600;
const DAY = 86_400;

/** One memory as a list of the tab has it. Every text in it is data and is drawn as text. */
export interface Memory {
  kb: string;
  id: string;
  title?: string;
  source_relative?: string;
  /** Absent from a search, and when its corpus did not answer: the open row reads it. */
  about?: MemoryAbout;
  /** What a search says in place of `about`. */
  found?: { sentence: string; place: string; created?: number; pinned: boolean; verdicts: MemoryVerdict[] };
  /** The agent named it after it was given. */
  used?: boolean;
  /** Its whole text, when it was saved from this tab a moment ago and kb may not have read it yet. */
  text?: string;
}

/** A memory id is unique in its corpus only. */
export const memKey = (m: { kb: string; id: string }): string => `${m.kb}/${m.id}`;

export const UNRESOLVED_TITLE = "(memory no longer resolves)";

export function rowTitle(r: Pick<Memory, "title">): string {
  return r.title && r.title.trim() !== "" ? r.title : UNRESOLVED_TITLE;
}

// Strip C0/DEL first (the runner refuses control bytes), then collapse space.
// eslint-disable-next-line no-control-regex
const oneLine = (t: string): string => t.replace(/[\u0000-\u0008\u000b-\u001f\u007f]/g, "").replace(/\s+/g, " ").trim();

const cut = (t: string, room: number): string => {
  const all = Array.from(t);
  return all.length > room ? `${all.slice(0, Math.max(0, room - 1)).join("").trimEnd()}\u2026` : t;
};

/**
 * The single-line reference pasted at the prompt: `[<title>] (<kb>/<rel>)`,
 * every whitespace run (newlines, CR, tabs) collapsed to one space, trimmed,
 * capped. Never ends with a newline, so a paste can never submit.
 */
export function flattenRef(r: Pick<Memory, "title" | "kb" | "source_relative">): string {
  const where = r.source_relative ? `${r.kb}/${r.source_relative}` : r.kb;
  const loc = oneLine(`(${where})`);
  let title = oneLine(rowTitle(r));
  // `[` + title + `] ` + loc: keep the locator whole, cut only the title.
  const room = REF_MAX - loc.length - 3;
  if (title.length > room) title = title.slice(0, Math.max(0, room - 1)).trimEnd() + "\u2026";
  const out = `[${title}] ${loc}`;
  return out.length > REF_MAX ? out.slice(0, REF_MAX).trimEnd() : out;
}

/**
 * The line that asks the agent to put a memory right, for the prompt and without Enter. One line whatever the title
 * or his words hold. The title is cut; his words and the command are whole.
 */
export function askLine(m: Pick<Memory, "kb" | "id" | "title">, right: string): string {
  const title = cut(oneLine(rowTitle(m)).replace(/"/g, "'"), ASK_TITLE);
  const words = oneLine(right);
  const what = words === "" ? "" : ` What is right: ${words}${/[.!?\u2026]$/.test(words) ? "" : "."}`;
  const line = `The kb memory ${oneLine(m.id)} "${title}" is wrong or old.${what} Check it, then run: kb remember "<text>" --summary "<sentence>" --supersedes ${oneLine(m.id)} --kb ${oneLine(m.kb)}`;
  return line.length > ASK_MAX ? line.replace(` "${title}"`, "") : line;
}

export function openHref(r: Pick<Memory, "kb" | "source_relative">): string | null {
  return r.source_relative ? artifactHref(r.kb, r.source_relative) : null;
}

export function sessionHref(sid: string): string {
  return `/sessions/${encodeURIComponent(sid)}`;
}

// ---- from the wire ---------------------------------------------------------

export const fromRecall = (h: SessionRecallHit): Memory => ({ kb: h.kb, id: h.id, title: h.title, source_relative: h.source_relative, about: h.about, used: h.used });

export const fromSaved = (h: SessionMemoryHit): Memory => ({ kb: h.kb, id: h.id, title: h.title, source_relative: h.source_relative, about: h.about });

export const fromAside = (m: SetAsideMemory): Memory => ({
  kb: m.kb,
  id: m.id,
  title: m.title,
  source_relative: m.source_relative,
  about: m.about.verdicts === undefined ? { ...m.about, verdicts: [m.verdict] } : m.about,
});

/** A hit of the search has no `about`: what it says of its reach is its links and its corpus. */
export function fromHit(h: RecallHit, kbs: readonly KbSummary[], nowMs: number): Memory {
  const links = h.linked_kbs ?? [];
  const own = kbs.find((k) => k.name === h.kb)?.memory_scope === "project";
  const place = h.global ? "all projects" : links.length > 0 ? names(links) : own ? projectName(h.kb) : h.pinned ? "all projects" : "shared";
  return {
    kb: h.kb,
    id: h.id,
    title: h.title,
    source_relative: h.source_relative,
    found: {
      sentence: h.summary ?? "",
      place,
      created: h.age_days === undefined ? undefined : nowMs / 1000 - h.age_days * DAY,
      pinned: h.pinned,
      verdicts: h.verdicts ?? [],
    },
  };
}

// ---- words -----------------------------------------------------------------

const names = (kbs: readonly string[]): string => [...new Set(kbs.map(projectName))].sort().join(", ");

/** The project of a corpus or a folder as verdicts name it. */
export const sameProject = (a: string | null | undefined, b: string | null | undefined): boolean => !!a && !!b && slugify(projectName(a)) === slugify(projectName(b));

/** Who gets it: the names of projects, "all projects", or "shared" when a project gets it only when it is named. */
export function placeText(m: Memory): string {
  const a = m.about;
  if (a === undefined) return m.found?.place ?? "";
  if (a.reach.every_project) return a.only_when_named ? "shared" : "all projects";
  return a.reach.projects.length === 0 ? "no project" : names(a.reach.projects);
}

const isOneOf = (p: string, mine: readonly string[]): boolean => mine.some((m) => sameProject(p, m));

/** Agents of this project get it. `mine`: the names it goes by. True when that is not known: the server decides. */
export function reaches(about: MemoryAbout | undefined, mine: readonly string[]): boolean {
  return about === undefined || about.reach.every_project || about.reach.projects.some((p) => isOneOf(p, mine));
}

/** Somebody else gets it too. */
export function reachesOthers(about: MemoryAbout | undefined, mine: readonly string[]): boolean {
  return about !== undefined && (about.reach.every_project || about.reach.projects.some((p) => !isOneOf(p, mine)));
}

const many = (n: number, one: string): string => `${n} ${one}${n === 1 ? "" : "s"} ago`;

/** "4 min ago", "3 weeks ago"; empty when the time is not known. */
export function agoText(unix: number | undefined, nowMs: number): string {
  if (unix === undefined || !(unix > 0)) return "";
  const s = Math.max(0, Math.floor(nowMs / 1000 - unix));
  if (s < MINUTE) return "now";
  if (s < HOUR) return `${Math.floor(s / MINUTE)} min ago`;
  if (s < DAY) return many(Math.floor(s / HOUR), "hour");
  const days = Math.floor(s / DAY);
  if (days === 1) return "yesterday";
  if (days < 14) return many(days, "day");
  if (days < 60) return many(Math.floor(days / 7), "week");
  if (days < 365) return many(Math.floor(days / 30), "month");
  return many(Math.floor(days / 365), "year");
}

export interface Said {
  wrong: MemoryVerdict | undefined;
  here: MemoryVerdict | undefined;
  useful: boolean;
}

/** What he said of it, as it counts for `project`. */
export function saidOf(verdicts: readonly MemoryVerdict[], project: string | null): Said {
  return {
    wrong: verdicts.find((v) => v.verdict === "wrong"),
    here: verdicts.find((v) => v.verdict === "not_here" && sameProject(v.project, project)),
    useful: verdicts.some((v) => v.verdict === "useful"),
  };
}

const isThis = (v: MemoryVerdict, kind: MemoryVerdict["verdict"], project: string | undefined): boolean => v.verdict === kind && (kind !== "not_here" || sameProject(v.project, project));

/** The list with one more verdict, and without it. The server's answer takes its place a moment later. */
export const withVerdict = (all: readonly MemoryVerdict[], kind: MemoryVerdict["verdict"], more: { project?: string; note?: string } = {}): MemoryVerdict[] => [
  ...withoutVerdict(all, kind, more.project),
  { verdict: kind, ...more, by: "you", at: Math.floor(Date.now() / 1000) },
];
export const withoutVerdict = (all: readonly MemoryVerdict[], kind: MemoryVerdict["verdict"], project?: string): MemoryVerdict[] => all.filter((v) => !isThis(v, kind, project));

/** "Claude Code reported it as wrong on 26 Dec: the reason". */
export function reportText(r: MemoryReport): string {
  const who = r.by === "you" ? "You" : r.by === "unknown" || r.by === "" ? "An agent" : launchHarnessLabel(r.by);
  const at = new Date(r.at * 1000);
  const when = r.at > 0 && !Number.isNaN(at.getTime()) ? ` on ${at.toLocaleDateString("en-GB", { day: "numeric", month: "short" })}` : "";
  const why = r.reason.trim();
  return `${who} reported it as wrong${when}${why === "" ? "." : `: ${why}`}`;
}

/** The first sentence of a text, for the field "One sentence". */
export function firstSentence(text: string, max: number): string {
  const line = text.split("\n").map((l) => l.trim()).find((l) => l !== "") ?? "";
  const end = /[.!?](?=\s)/.exec(line);
  return cut(end ? line.slice(0, end.index + 1) : line, max);
}
