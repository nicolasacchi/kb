// TERMUI — the one name ladder for a terminal row. Pure: no React, no DOM, no
// clock, no storage. A name comes only from facts the daemon or the program
// itself reported (the operator's label, the harness's own session name, the
// terminal title the program set, the daemon's derived name, or else where,
// under what and when the terminal started) or from the name this browser last
// saw the row carry; it is never read off screen text.
// Every surface that names a terminal goes through `resolveTitle`.

import type { LiveStatusRow } from "../../api/generated/LiveStatusRow";
import { formatHistoryTime } from "../../lib/time";
import type { TitleSource } from "./runState";

/**
 * The runner facts of a terminal worth keeping past its holder: a terminal
 * that stops answering is listed with none of them (see terminal/useTerms.ts).
 * A field this browser never learned is "" (or 0).
 */
export interface RememberedFacts {
  cwd: string;
  harness: string;
  /** `TermRow.started_unix`. */
  started: number;
  /** `TermRow.session_id` when the terminal last answered; absent when it had none. */
  sid?: string;
  /** `TermRow.label` and `TermRow.pinned` as last reported; absent when the runner never said. */
  label?: string | null;
  pinned?: boolean;
  /** The program title last reported, tidied, and the session it was first seen under (see terminal/termEdits.ts). */
  title?: string;
  titleSid?: string;
}

/** What this browser remembers about one terminal: its automatic name and its last known facts (see termPrefs.ts). */
export interface AutoNameEntry {
  /** The last automatic name the row carried; "" while only a program title is known. */
  name: string;
  /** The rung that produced `name`. */
  source: "native" | "osc" | "derived";
  /** The session `name` was resolved under; absent when the row had none (and on older entries). */
  sid?: string;
  /** The program's own terminal title (OSC 0/2), cleaned; absent when none was seen. */
  osc?: string;
  /** The session `osc` was seen under; absent when it was not known. The title names that session only. */
  oscSid?: string;
  /** Where and what the terminal last was; absent until the list reported it. */
  facts?: RememberedFacts;
  /** Epoch milliseconds the entry was last written. */
  at: number;
}

export interface TitleContext {
  /** `TermRow.harness`. */
  harness: string;
  /** Basename of the cwd. */
  project: string;
  cwd: string;
}

export interface TitleInput {
  /** `TermRow.id`: the last-resort name of a row about which nothing else is known. */
  id: string;
  label: string | null;
  live: LiveStatusRow | null;
  /** A session is bound to the terminal (verified `session_id`). */
  bound: boolean;
  /** That session's id (`TermRow.session_id`), null when unbound. */
  sid: string | null;
  /** The row is shown as ended (the pane died, or its holder does not answer). */
  paneDead: boolean;
  project: string;
  harness: string;
  cwd: string;
  /** `TermRow.started_unix`; absent or 0 when unknown. */
  started?: number;
  /**
   * `TermRow.title`: the title the program set on its terminal, for the session
   * that is bound (null: none). Absent when the runner does not report titles;
   * the one this browser remembers stands in then.
   */
  programTitle?: string | null;
  remembered: AutoNameEntry | undefined;
}

export const MAX_TITLE_CHARS = 60;
export const STARTING_TITLE = "starting…";

/**
 * A terminal in the name of a control that stands beside others of its kind ("Open <this> beside"). Every
 * terminal that has not reported yet has the same title, so there the project and the harness are said too.
 */
export function titleAmongOthers(r: { title: string; project: string; harness: string }): string {
  return r.title === STARTING_TITLE ? [r.title, r.project, r.harness].filter((s) => s !== "").join(", ") : r.title;
}

// eslint-disable-next-line no-control-regex
const CONTROL_RE = /[\u0000-\u001f\u007f-\u009f]/g;
// Zero-width, bidi and other format characters that render as nothing. The
// emoji variation selector (U+FE0F) is not here: a card title's emoji needs it.
const INVISIBLE_RE = /[\u00AD\u061C\u200B-\u200F\u202A-\u202E\u2060-\u206F\uFEFF]/g;
// Status glyphs harnesses animate at the head of the terminal title: the
// braille spinner block, the asterisk/star family, dots, circles, the hourglass.
const LEADING_GLYPHS_RE =
  /^(?:(?:[\u2800-\u28FF\u2733\u273B\u273D\u2736\u2722\u00B7\u2022\u25CF\u25CB\u25D0-\u25D3\u23F3]\uFE0F?)+(?:\s+|$))+/;
// omp's card title: an emoji, a space, an upper-case code, a colon, the text.
// Emoji presentation only, so the text-style asterisks Claude Code animates
// never qualify and one title cannot flip between two names.
const CARD_TITLE_RE = /^\p{Emoji_Presentation}\uFE0F? [A-Z][A-Z0-9_-]*: \S/u;
const VISIBLE_RE = /[^\s\uFE0E\uFE0F]/;
const USER_HOST_RE = /^[^\s@:/]+@[^\s@:/]+(?::\s?\S*)?$/;
const BARE_PATH_RE = /^[~/]\S*$/;

const PROGRAM_NAMES: ReadonlySet<string> = new Set([
  "claude",
  "claude code",
  "codex",
  "omp",
  "opencode",
  "grok",
  "terminal",
  "tmux",
  "bash",
  "zsh",
  "sh",
  "fish",
]);

/**
 * A raw program title as one clean line: line breaks become spaces, control and
 * invisible characters go, leading status glyphs go (a card title keeps its
 * emoji), whitespace collapses. The result is stable across spinner frames, so
 * a caller can compare it to decide whether a title really changed.
 */
export function stripTitleNoise(raw: string): string {
  const flat = raw.replace(/\s+/g, " ").replace(CONTROL_RE, "").replace(INVISIBLE_RE, "").trim();
  const body = CARD_TITLE_RE.test(flat) ? flat : flat.replace(LEADING_GLYPHS_RE, "");
  return body.replace(/\s+/g, " ").trim();
}

function capTitle(s: string): string {
  if (s.length <= MAX_TITLE_CHARS) return s; // UTF-16 length bounds the code point count
  const points = Array.from(s);
  if (points.length <= MAX_TITLE_CHARS) return s;
  return `${points.slice(0, MAX_TITLE_CHARS - 1).join("").trimEnd()}…`;
}

/**
 * A harness or program title as a name, or null when it says nothing the row
 * does not already show: empty, the harness or a shell/program name, a
 * `user@host[:path]` echo, the cwd, the project name, or a bare path.
 */
export function tidyTitle(raw: string, ctx: TitleContext): string | null {
  if (typeof raw !== "string") return null;
  const s = stripTitleNoise(raw);
  if (!VISIBLE_RE.test(s)) return null;
  const lower = s.toLowerCase();
  if (lower === ctx.harness.trim().toLowerCase() || PROGRAM_NAMES.has(lower)) return null;
  if (USER_HOST_RE.test(s) || BARE_PATH_RE.test(s)) return null;
  if (s === ctx.project || s === ctx.cwd || s === ctx.cwd.replace(/\/+$/, "")) return null;
  return capTitle(s);
}

/**
 * What a row with no name of its own is called: its project, its harness and
 * the time it started ("kb, codex, 14:32"), each part only when it is known.
 * All parts come from the row itself and are always written, so the name does
 * not change when another terminal appears or goes.
 */
function fallbackName({ project, harness, started = 0 }: TitleInput): string {
  const parts = [project];
  if (harness !== "") parts.push(harness);
  if (started > 0) parts.push(formatHistoryTime(started, "hhmm-only"));
  return parts.join(", ");
}

/**
 * The ONE ladder: operator label, the name a person gave the session, the harness's own session name, the title
 * the program set on its terminal, the daemon's derived name, the name this
 * browser last saw, then a fallback. A rung whose value tidies to nothing
 * falls through to the next. The program title is the one the runner reports;
 * only where it reports none at all does the one a panel in this browser last
 * saw stand in. A program title stamped with a session names
 * that session only: once the terminal is bound to another (or to none) it
 * falls through, so an old task's title cannot outrank the new session's name.
 * A remembered name is for the row that has lost its facts (ended, unbound, or
 * still the same session): a row bound to a DIFFERENT session never shows it.
 * The fallback is `fallbackName`, except for a row with no harness and no session
 * (a terminal that does not answer and was never seen answering): its project
 * is only a heading, so its id is the one thing that tells it apart.
 */
export function resolveTitle(input: TitleInput): { title: string; source: TitleSource } {
  const { label, live, remembered } = input;
  if (label !== null && label !== "") return { title: label, source: "label" };
  // The name a person gave the session, where the list of terminals does not say it.
  const given = live?.name_source === "operator" ? live.name : null;
  if (given) return { title: given, source: "label" };
  const ctx: TitleContext = { harness: input.harness, project: input.project, cwd: input.cwd };
  const tidy = (raw: string | null | undefined): string | null => (raw == null ? null : tidyTitle(raw, ctx));

  const native = live?.name_source === "native" ? tidy(live.name) : null;
  if (native !== null) return { title: native, source: "native" };

  const oscSid = remembered?.oscSid;
  const seen = oscSid === undefined || oscSid === input.sid ? remembered?.osc : undefined;
  const osc = tidy(input.programTitle === undefined ? seen : input.programTitle);
  if (osc !== null) return { title: osc, source: "osc" };

  const derived = live === null ? null : tidy((live.name_source === "derived" ? live.name : undefined) ?? live.title);
  if (derived !== null) return { title: derived, source: "derived" };

  if (
    remembered !== undefined &&
    remembered.name !== "" &&
    (remembered.sid === undefined || input.sid === null || remembered.sid === input.sid)
  ) {
    return { title: remembered.name, source: "memory" };
  }

  if (!input.paneDead && !input.bound) return { title: STARTING_TITLE, source: "fallback" };
  return { title: input.harness === "" && input.sid === null ? input.id : fallbackName(input), source: "fallback" };
}
