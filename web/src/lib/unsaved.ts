// The words for a session its agent no longer saves to its own file (`status.save` of the live row, `live.save`
// of the session card). One place, so the live row, the session page and the terminal's title bar say the same.

import type { SaveNote } from "../api/generated/SaveNote";

export type UnsavedNote = {
  /** Short, for a chip. */
  label: string;
  /** The whole message. */
  text: string;
};

/** "14:05" today, else "Dec 23, 14:05", in the reader's own time. */
export function clockText(unixSecs: number, nowMs: number): string {
  const d = new Date(unixSecs * 1000);
  const time = { hour: "2-digit", minute: "2-digit" } as const;
  return d.toDateString() === new Date(nowMs).toDateString()
    ? d.toLocaleTimeString(undefined, time)
    : d.toLocaleString(undefined, { month: "short", day: "numeric", ...time });
}

/** What stopping the agent costs then: Resume starts it again from its own file. Null while it costs nothing. */
export function unsavedLoss(save: SaveNote | null | undefined, nowMs: number = Date.now()): string | null {
  const note = unsavedNote(save, nowMs);
  if (note === null) return null;
  return `${note.text} What was said since then does not come back with Resume. Have it write what matters to a file first.`;
}

/** Null while the session is saved, or nothing is known. `missing` is what the daemon found by itself: the agent may be
 *  too old to say more. */
export function unsavedNote(save: SaveNote | null | undefined, nowMs: number = Date.now()): UnsavedNote | null {
  if (!save || (save.state !== "behind" && save.state !== "missing")) return null;
  const since = typeof save.since === "number" && Number.isFinite(save.since) ? ` since ${clockText(save.since, nowMs)}` : "";
  if (save.state === "missing")
    return {
      label: `Not saved${since}`,
      text: `kb gets nothing of this session any more${since}. What is said now can be lost when the agent ends.`,
    };
  const copy = save.copy === true ? "kb keeps a copy." : "kb has no copy, so the rest is lost when the agent ends.";
  return {
    label: `Not saved${since}`,
    text: `The agent no longer saves this session to its own file${since}. ${copy}`,
  };
}
