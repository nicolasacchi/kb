// The page that compares answers: which part of a conversation is the answer to the question that was sent, and what
// a column says when there is none. Pure: no React, no DOM.

import type { TailWriting } from "../../api/convTail";
import type { Turn } from "../../api/generated/Turn";
import { awaitsAgents } from "../../lib/liveSessionLanes";
import { formatHistoryTime } from "../../lib/time";
import { tellApart } from "@kb/ui/tellApart";
import { groupTurns } from "../convview/convKinds";
import { promptText } from "../convview/convState";
import type { HubRow } from "../hub/termHub";
import { lastExchange } from "../review/lastAnswer";

/** The question as it was sent to a terminal. */
export interface Asked {
  readonly text: string;
  /** Epoch ms, this browser's clock. */
  readonly at: number;
}

/** So far may this browser's clock be from the host's. */
export const CLOCK_SLACK_MS = 120_000;
/** A question that does not show in the conversation yet is on its way for so long. */
export const START_MS = 60_000;

/** Runs of spaces and line ends are not kept by every harness. */
const flat = (text: string): string => text.replace(/\s+/g, " ").trim();

/** The turn is from before the question: one with the same words is another one. A turn without a time is not. */
export function beforeAsked(turn: Pick<Turn, "ts"> | undefined, at: number): boolean {
  const written = turn?.ts == null ? Number.NaN : Date.parse(turn.ts);
  return written < at - CLOCK_SLACK_MS;
}

export interface Answer {
  /** It is the answer to the question; false: the question is not in these turns, and this is the last answer. */
  readonly found: boolean;
  /** Another prompt came after it. */
  readonly later: boolean;
  /** The agent's turns. */
  readonly turns: readonly Turn[];
}

/** The agent's turns since the prompt that is the question (the newest one with its words), else since the last prompt. */
export function answerTo(turns: readonly Turn[], asked: Asked | null): Answer {
  const wanted = asked === null ? "" : flat(asked.text);
  if (asked !== null && wanted !== "") {
    const { blocks } = groupTurns(turns);
    for (let i = blocks.length - 1; i >= 0; i -= 1) {
      const { human } = blocks[i];
      if (human === null || flat(promptText(human)) !== wanted || beforeAsked(human, asked.at)) continue;
      // A human turn without words of its own (a notice) does not end the answer.
      let end = i + 1;
      while (end < blocks.length && blocks[end].human !== null && flat(promptText(blocks[end].human as Turn)) === "") end += 1;
      return { found: true, later: end < blocks.length, turns: blocks.slice(i, end).flatMap((b) => b.assistants) };
    }
  }
  return { found: false, later: false, turns: lastExchange(turns).answers };
}

/** The last text the agent wrote in these turns, and the turn it is in; null when it wrote none. */
export function lastText(turns: readonly Turn[]): { text: string; turn: Turn } | null {
  for (let t = turns.length - 1; t >= 0; t -= 1) {
    const turn = turns[t];
    for (let i = turn.items.length - 1; i >= 0; i -= 1) {
      const item = turn.items[i];
      if (item.item === "Prose" && item.text.trim() !== "") return { text: item.text, turn };
    }
  }
  return null;
}

/** The text of the message that is being written; null while it only thinks. */
export function writtenText(writing: TailWriting | undefined): string | null {
  const text = (writing?.blocks ?? []).filter((b) => b.kind === "text").map((b) => b.text).join("\n\n");
  return text.trim() === "" ? null : text;
}

/** The session whose conversation the column shows: the one that is bound, or the one an ended terminal had. */
export function sessionOf(row: HubRow | null): string | undefined {
  return row?.term.session_id ?? row?.term.ended?.resume.resume_sid ?? undefined;
}

/** Unix seconds since when the agent of `row` writes nothing; null while it works, and when that is not known. */
export function quietSince(row: HubRow): number | null {
  if (row.run === "needs") return row.needsSince;
  return row.run === "idle" || row.run === "stalled" ? (row.live?.since_unix ?? null) : null;
}

/** The question was sent a moment ago and the agent has not ended a turn since: that it does not show yet says nothing. */
export function onItsWay(row: HubRow, asked: Asked, now: number): boolean {
  if (row.run === "needs" || row.run === "ended" || now - asked.at >= START_MS) return false;
  return !(row.run === "idle" && row.live !== null && row.live.since_unix * 1000 >= asked.at);
}

/** Nothing more comes in this column by itself. */
export function isFinished(row: HubRow | null, asked: Asked | null, now: number): boolean {
  if (row === null || row.run === "ended") return true;
  // Its background agents report back in a turn of their own.
  if (row.live !== null && awaitsAgents(row.live, now / 1000)) return false;
  return row.run === "idle" && (asked === null || !onItsWay(row, asked, now));
}

/** How many answers are there, in words. */
export function progressText(finished: number, asking: number, all: number): string {
  const done = finished === all ? `All ${all} finished` : `${finished} of ${all} finished`;
  return asking === 0 ? done : `${done}, ${asking} ${asking === 1 ? "asks" : "ask"} you something`;
}

export interface ColumnName {
  readonly name: string;
  /** What sets it apart from the others with the same name; null when nothing has to. */
  readonly hint: string | null;
}

/** So much of a name shows in a column and in the strip of names. */
const NAME_SHOWN = 24;

/** The names of the columns, told apart. A terminal that is gone has its id. */
export function columnNames(ids: readonly string[], rows: readonly (HubRow | null)[]): ColumnName[] {
  const hints = tellApart(
    ids.map((id, i) => {
      const row = rows[i];
      if (row === null) return { name: id, hints: [] };
      const { harness, started_unix: started } = row.term;
      return {
        name: row.title,
        hints: [harness, row.activity.model, row.project, row.activity.branch, started > 0 ? `started ${formatHistoryTime(started, "hhmm-only")}` : null, id],
      };
    }),
    NAME_SHOWN,
  );
  return ids.map((id, i) => ({ name: rows[i]?.title ?? id, hint: hints[i] }));
}
