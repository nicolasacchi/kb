// WAYS-BUTTON - the words and the rules of the two actions at one of the person's messages: "Try another way" and
// "Go back to here". Pure, no React. The reasons why one is not possible are the daemon's own sentences
// (`TermWayWhy::words`): they are shown as they come, one at a time.
//
// Nothing here is false: what kb does not know is not said, or said to be not known.

import type { SessionWay } from "../../api/generated/SessionWay";
import type { TermWayPlan } from "../../api/generated/TermWayPlan";
import type { TermWayStep } from "../../api/generated/TermWayStep";
import type { Turn } from "../../api/generated/Turn";
import type { WayPoint } from "../../api/generated/WayPoint";
import type { TermRow } from "../../api/terms";
import { promptText } from "../convview/convState";
import type { LeftBehind } from "../convview/mergeTurns";

export const FROM_HERE = "From here";
export const FROM_EARLIER = "From an earlier message...";
export const NOW_ROW = "Now, the end of the conversation";
export const SHOW_OLDER = "Show older";
export const TRY_WAY = "Try another way";
export const GO_BACK = "Go back to here";
export const PUT = "Put that message on the prompt";
export const RETURN = "Return to the earlier way";
export const SWITCH = "Switch to the earlier way";
export const TITLE_MESSAGE = "From this message";
export const TITLE_NOW = "From now";
export const STAYS = "This one stays as it is.";
export const SAME_FILES = "Files stay as they are now. Both ways use the same files.";
export const WORKS_NOW = "The first one is working now. Wait until it stops before you send, because both change the same files.";
export const IN_A_TURN = "This message was sent while it was working. The new way starts from the last complete step before it.";
export const NO_FILE_KNOWN = "kb knows of no file changed after this message.";
export const OTHERS_MAY = "Commands may have changed others.";
export const OMP_NO_FILES = "omp cannot put files back.";
export const SENDS_AGAIN = "The first message you send there sends the earlier conversation again, so a long one uses more of your limit.";
export const REWIND = "Claude Code can put back some files it changed itself: type /rewind in this terminal before you go back. It puts them back whole, so later changes to them are lost, and it does not undo commands.";
export const REWIND_IN_WAY = "In a way that kb made, /rewind cannot put back files from before the two part.";
export const NOT_READ = "kb could not look at this conversation now. Close this and try again.";
export const NOT_SAVED = "kb has not saved the messages of this conversation yet.";
export const LOOKING = "One moment.";

/** The tools whose conversations kb can copy up to a message. */
export const hasWays = (harness: string): boolean => harness === "claude" || harness === "omp";

const plural = (n: number, one: string): string => `${n} ${n === 1 ? one : `${one}s`}`;

/** The first line of a message, in quotes. */
export function firstLine(text: string): string {
  const line = text.split("\n").find((l) => l.trim() !== "")?.trim() ?? "";
  return `"${line}"`;
}

/** What a tool writes in the person's place: a command, a notification, a stopped answer, the summary of a compaction. */
const TOOL_TEXT =
  /^\s*(<(command-|local-command-|bash-|task-notification|system-reminder)|\[Request interrupted by user|This session is being continued from a previous conversation)/;

/** A message the person wrote: no answer, no command, no notification, none of a helper. */
export const isMine = (t: Turn): boolean =>
  t.role === "human" && !t.sidechain && t.items.some((it) => it.item === "Prose" && it.text.trim() !== "" && !TOOL_TEXT.test(it.text));

/** One action of the sheet: what it does in two lines, the second of which is the reason where it is not possible. */
export interface WayAction {
  says: string;
  second: string;
  off: boolean;
}

export interface SheetView {
  way: WayAction;
  /** Null for the end of the conversation: there is nothing to go back to. */
  back: WayAction | null;
  notes: readonly string[];
}

const staysBehind = (after: number | undefined): string => {
  if (after === undefined) return "This message and what came after it stay in the earlier way.";
  if (after === 0) return "This message stays in the earlier way.";
  return `This message and your ${after} after it stay in the earlier way.`;
};

/** What the sheet says of the plan. `plan` undefined: it is being read; null: it could not be. */
export function sheetView(plan: TermWayPlan | null | undefined, atMessage: boolean): SheetView {
  const waits = plan === undefined;
  const no = plan === null ? NOT_READ : undefined;
  const says = !atMessage
    ? "Opens a new terminal that goes on from here."
    : plan?.first
      ? "Opens a new terminal with a new session, in the same folder."
      : "Opens a new terminal that starts just before this message.";
  const noWay = no ?? plan?.no_way?.words;
  const way = { says, second: waits ? LOOKING : (noWay ?? STAYS), off: waits || noWay !== undefined };
  const notes: string[] = [];
  if (plan?.works && noWay === undefined) notes.push(WORKS_NOW);
  if (plan?.in_a_turn) notes.push(IN_A_TURN);
  if (plan && plan.pictures > 0) notes.push(picturesWords(plan.pictures));
  if (!atMessage) return { way, back: null, notes };
  const noBack = no ?? plan?.no_back?.words;
  const back = {
    says: "This terminal starts again just before this message.",
    second: waits ? LOOKING : (noBack ?? staysBehind(plan?.after)),
    off: waits || noBack !== undefined,
  };
  return { way, back, notes };
}

export const picturesWords = (n: number): string =>
  n === 1
    ? "Its picture is not put on the prompt. Attach it again if you need it."
    : `Its ${n} pictures are not put on the prompt. Attach them again if you need them.`;

/** The sentences behind `More`. `files`: those kb knows of; null where it knows of none. */
export function moreView(plan: TermWayPlan | null | undefined, harness: string, inWay: boolean): { files: { says: string; names: readonly string[] } | null; says: readonly string[] } {
  const names = plan?.changed_files ?? [];
  // Before kb looked, or when it could not, nothing is said of the files.
  const none = names.length === 0 && plan ? [NO_FILE_KNOWN] : [];
  const tool = harness === "omp" ? [OMP_NO_FILES] : [REWIND, ...(inWay ? [REWIND_IN_WAY] : [])];
  return {
    files: names.length === 0 ? null : { says: `At least ${plural(names.length, "file")} ${names.length === 1 ? "was" : "were"} changed after this message:`, names },
    says: [...none, ...(plan ? [OTHERS_MAY] : []), ...tool, SENDS_AGAIN],
  };
}

// ---------------------------------------------------------------------------
// The line after an act
// ---------------------------------------------------------------------------

/** What this browser remembers of its own press, until the first message is sent. Never the text of a message. */
export interface Pressed {
  request: string;
  act: "way" | "back" | "return";
  /** The conversation the message is in. */
  from: string;
  turnId?: string;
  /** Where the message stands in the capture, when it does. */
  ordinal?: number;
  n?: number;
  name?: string;
  at: number;
}

export interface StartLine {
  says: string;
  put: boolean;
  back: boolean;
  /** Something is wrong or takes long. */
  warns: boolean;
}

const FAILED_SAID_S = 600;

/**
 * The one line of a terminal that begins at an earlier message, until the first message is sent in it. Null: nothing
 * to say, or the daemon does not tell of a change: what this browser remembers may be long over then. `sent`: this
 * page saw it work already, before the daemon's answer says so.
 */
export function startLine(step: TermWayStep | null, mine: Pressed | null, origin: SessionWay | undefined, sent: boolean, nowMs: number): StartLine | null {
  if (step === null || sent) return null;
  const { act } = step;
  // What did not work is said for a while, not for ever.
  const recent = nowMs / 1000 - step.at_unix < FAILED_SAID_S;
  const words = recent ? step.no?.words : undefined;
  const opened = step.state === "opened";
  if (words !== undefined && !opened) return { says: words, put: false, back: false, warns: true };
  if (step.state === "failed" || !step.fresh || act === "return") return null;
  const n = origin?.left_at.n ?? mine?.n;
  if (act === "back") {
    const to = n === undefined ? "an earlier message" : `before message ${n}`;
    return { says: opened ? `You went back to ${to}.` : `Going back to ${to}.`, put: opened, back: opened, warns: false };
  }
  // The end of a conversation has no message to put back.
  const at = step.turn_id ?? mine?.turnId;
  const title = origin?.title?.trim() || mine?.name?.trim() || "";
  const of = title === "" ? "the other one" : `"${title}"`;
  if (at === undefined && n === undefined) return { says: `This goes on from ${of}.`, put: false, back: false, warns: false };
  const before = n === undefined ? "an earlier message" : `message ${n}`;
  // Until the session began the program may show a question, and the text would go into that.
  return { says: `This starts just before ${before} of ${of}.`, put: opened && at !== undefined, back: false, warns: false };
}

/** The earlier way of a terminal that kb took back, to switch to. */
export const earlierWay = (row: Pick<TermRow, "origin"> | undefined): string | undefined =>
  row?.origin?.kind === "back" && row.origin.by === "you" ? row.origin.session_id : undefined;

// ---------------------------------------------------------------------------
// What stays on the page after going back
// ---------------------------------------------------------------------------

/**
 * The id the turn `id` has in the copy `sid`. A copy of Claude Code keeps the ids. Those of omp end in the first
 * group of the session's own id (`turn_id_from_uuid` over `entry_uuid`).
 */
export function idInCopy(harness: string, id: string, sid: string): string {
  if (harness !== "omp" || !/^t-[0-9a-f]{12}$/.test(id) || !/^[0-9a-f]{8}-[0-9a-f]{4}-/.test(sid)) return id;
  return `${id.slice(0, 10)}${sid.slice(9, 13)}`;
}

/**
 * The turns before `turnId`, as the copy `sid` has them. Null when that turn is not among them. Helper turns that
 * began before it stay.
 */
export function cutBefore(turns: readonly Turn[], turnId: string, harness: string, sid: string): Turn[] | null {
  const at = turns.findIndex((t) => t.id === turnId);
  if (at < 0) return null;
  return turns.slice(0, at).map((t) => {
    const id = idInCopy(harness, t.id, sid);
    return id === t.id ? t : { ...t, id };
  });
}

/** `before`, and after it what the copy's own capture has. Its own turns win. */
export function joinCopy(before: readonly Turn[], own: readonly Turn[]): readonly Turn[] {
  if (own.length === 0) return before;
  const at = before.findIndex((t) => t.id === own[0].id);
  return at < 0 ? own : [...before.slice(0, at), ...own];
}

/**
 * What of `before` was left behind in the copy too. `at`: the message it goes back to. When that was itself left behind,
 * the turns right before it are its own beginning, so they are part of the conversation again.
 */
export function leftBefore(left: LeftBehind | undefined, before: readonly Turn[], at: string): LeftBehind | undefined {
  if (left === undefined || !left.ids.includes(at)) return left;
  const ids = new Set(left.ids);
  for (let i = before.length - 1; i >= 0; i -= 1) {
    if (before[i].sidechain) continue;
    if (!ids.delete(before[i].id)) break;
  }
  return { ids: [...ids], notes: left.notes.filter((n) => ids.has(n.turn_id)) };
}

export function leftInCopy(left: LeftBehind | undefined, harness: string, sid: string): LeftBehind | undefined {
  if (left === undefined || harness !== "omp") return left;
  return {
    ids: left.ids.map((id) => idInCopy(harness, id, sid)),
    notes: left.notes.map((n) => ({ ...n, turn_id: idInCopy(harness, n.turn_id, sid) })),
  };
}

/** The line where the terminal went back, before the copy's own capture has one. */
export function wentBackPoint(step: TermWayStep, origin: SessionWay | undefined, harness: string, last: string | undefined): WayPoint {
  const known = origin?.kind === "back" && origin.session_id === step.from_session_id ? origin : null;
  const way: SessionWay = known ?? {
    kind: "back",
    harness,
    session_id: step.from_session_id,
    captured: true,
    left_at: {},
    by: "you",
    at_unix: step.at_unix,
    state: step.state,
    proof: "act",
  };
  return { ...(last === undefined ? {} : { turn_id: last }), origin: true, way };
}

/** What the page says of a message it holds. */
export const messageText = (t: Turn): string => promptText(t);
