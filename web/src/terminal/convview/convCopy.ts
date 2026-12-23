// Conversation view: when does Ctrl/Cmd+C mean "copy the selection" rather
// than "send ^C to the terminal", and what "Copy conversation" copies. Pure;
// the caller computes `selectionInView` from the live DOM selection.

import type { Turn } from "../../api/generated/Turn";
import { agentName } from "../harnessCaps";
import { answerText, promptText } from "./convState";
import type { TurnBlock } from "./convKinds";

export interface CopyKeyEvent {
  type: string;
  key: string;
  ctrlKey: boolean;
  metaKey: boolean;
  shiftKey: boolean;
  altKey: boolean;
}

/**
 * "copy" only for a keydown of Ctrl+C or Cmd+C (Shift allowed, so Ctrl+Shift+C
 * works too) with a non-empty selection inside the view; null otherwise.
 */
export function convCopyAction(ev: CopyKeyEvent, selectionInView: boolean): "copy" | null {
  if (ev.type !== "keydown") return null;
  if (!selectionInView) return null;
  if (ev.altKey) return null;
  if (ev.ctrlKey === ev.metaKey) return null; // exactly one of Ctrl / Cmd
  return ev.key === "c" || ev.key === "C" ? "copy" : null;
}

/** True only for a non-collapsed selection whose BOTH ends are inside `root`. */
export function selectionInsideView<N>(
  sel: { isCollapsed: boolean; anchorNode: N | null; focusNode: N | null } | null,
  root: { contains(node: N): boolean } | null,
): boolean {
  if (!sel || !root || sel.isCollapsed) return false;
  if (!sel.anchorNode || !sel.focusNode) return false;
  return root.contains(sel.anchorNode) && root.contains(sel.focusNode);
}

/**
 * The loaded conversation as Markdown: who speaks in bold, then the text, the turns of one speaker in
 * a row under one name. The text is what the per-turn copy buttons copy, so tool output is left out
 * and a turn that only ran tools adds nothing. `turns` counts the turns that did. `unfinishedId` is the
 * turn still being written: it is left out, as its own copy button is off.
 */
export function conversationMarkdown(blocks: readonly TurnBlock[], harness: string, unfinishedId?: string): { text: string; turns: number } {
  const out: string[] = [];
  let turns = 0;
  let speaker = "";
  const add = (who: string, turn: Turn, text: string): void => {
    if (turn.id === unfinishedId || text.trim() === "") return;
    turns += 1;
    const by = turn.role === "human" ? "human" : "agent";
    if (by !== speaker) out.push(`**${who}**`);
    speaker = by;
    out.push(text);
  };
  for (const b of blocks) {
    if (b.human) add("You", b.human, promptText(b.human));
    for (const t of b.assistants) add(agentName(harness), t, answerText(t));
  }
  return { text: out.length === 0 ? "" : `${out.join("\n\n")}\n`, turns };
}

/** What the toast says after "Copy conversation": how much, and every part of the conversation that is not in it. */
export function copiedConversationText(turns: number, missing: { older: boolean; newer: boolean; unfinished: boolean }): string {
  const n = `Copied ${turns} turn${turns === 1 ? "" : "s"}`;
  const out = [
    missing.older ? "Older turns are not loaded, so they are not in it." : "",
    missing.newer ? "Newer turns are not in it until the next capture." : "",
    missing.unfinished ? "The answer still being written is not in it." : "",
  ].filter((s) => s !== "");
  return out.length === 0 ? n : `${n}. ${out.join(" ")}`;
}
