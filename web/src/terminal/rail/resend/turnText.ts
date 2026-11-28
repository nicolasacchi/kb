// CONVRESEND — the FULL text of one human turn. A Conversation row carries only
// a capped preview (`ConvRow.prompt` <= 160 chars), so a prompt is never put
// back into the terminal from the row: it is re-read on click from the existing
// capture-scoped `/view` route, windowed to the one turn (`turns=N..N`, keyed
// on the turn ordinal, which is exactly `ConvRow.n`). Read on demand, never
// prefetched, never cached: the text is data and lives only in the call.

import { currentDaemonBase } from "../../../api/base";
import type { SessionViewResponse } from "../../../api/generated/SessionViewResponse";

/** The human turn `n`'s prose, joined; null when there is no such turn or it has no prose. */
export function promptOfTurn(view: Partial<SessionViewResponse>, n: number): string | null {
  const turn = (view.turns ?? []).find((t) => t.ordinal === n && t.role === "human" && !t.sidechain);
  if (!turn) return null;
  const parts: string[] = [];
  for (const item of turn.items) {
    if (item.item === "Prose" && item.text.trim() !== "") parts.push(item.text);
  }
  return parts.length === 0 ? null : parts.join("\n\n");
}

export async function fetchTurnPrompt(sid: string, n: number, signal?: AbortSignal): Promise<string> {
  const r = await fetch(
    `${currentDaemonBase()}/api/sessions/${encodeURIComponent(sid)}/view?fields=turns&turns=${n}..${n}`,
    { headers: { Accept: "application/json" }, signal },
  );
  if (!r.ok) throw new Error(`turn read: HTTP ${r.status}`);
  const text = promptOfTurn((await r.json()) as Partial<SessionViewResponse>, n);
  if (text === null) throw new Error("turn read: no prompt text");
  return text;
}
