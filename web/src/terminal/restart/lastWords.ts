// The last words of a conversation, for an opened row: the person's last message, the last answer, and what the
// agent did last. From the live tail first; what the tail no longer holds comes from the last capture. Pure.

import type { TailTurnWire } from "../../api/convTail";
import type { ConvRow } from "../../api/generated/ConvRow";

export interface LastWords {
  message: { text: string; at: string | null } | null;
  answer: string | null;
  doing: string | null;
}

export function lastWords(turns: readonly TailTurnWire[], saved: ConvRow | undefined, lastLine: string | undefined): LastWords {
  let message: LastWords["message"] = null;
  let answer: string | null = null;
  let doing: string | null = null;
  // From the newest back, and no further than the person's last message: older words are not the last ones.
  for (let t = turns.length - 1; t >= 0 && message === null; t -= 1) {
    const turn = turns[t];
    if (turn.sidechain) continue;
    for (let i = turn.items.length - 1; i >= 0; i -= 1) {
      const it = turn.items[i];
      if (turn.role === "human") {
        const text = it.item === "Prose" ? it.text : it.item === "Command" ? `${it.name} ${it.args ?? ""}`.trim() : null;
        if (text !== null && message === null) message = { text, at: turn.ts };
      } else if (it.item === "Prose") answer ??= it.text;
      else if (it.item === "ToolCall") doing ??= `${it.name} ${it.headline}`.trim();
    }
  }
  if (message === null && saved !== undefined) {
    message = { text: saved.prompt, at: saved.ts };
    answer ??= saved.answer;
  }
  return { message, answer: answer ?? (lastLine || null), doing };
}
