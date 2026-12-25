// "Ask all again": one message to every terminal that is compared, by the rules of Send to several.

import { useId, type ReactElement } from "react";
import type { HubRow } from "../hub/termHub";
import { ManyField } from "../many/ManyField";
import { canChoose, totals } from "../many/manyModel";
import { hasMessage, sameMessage } from "../many/manyStore";
import { askAgain, useAskAgain } from "./askStore";
import "../many/many.css";

export function AskAgain({ ids, rows, phone, onLeave }: { ids: readonly string[]; rows: readonly (HubRow | null)[]; phone: boolean; onLeave: () => void }): ReactElement {
  const state = useAskAgain((s) => s);
  const { text, sending, stop } = state;
  const hintId = useId();
  const results = new Map([...state.results].filter(([id]) => ids.includes(id)));
  const same = sameMessage(state);
  const free = rows.filter((r): r is HubRow => r !== null && canChoose(r));
  const targets = free.filter((r) => !(same && hasMessage(results.get(r.term.id))));
  const again = same && targets.length > 0 && targets.every((r) => results.get(r.term.id)?.kind === "refused");
  const ready = !sending && targets.length > 0 && text.trim() !== "";
  const send = (): void => {
    if (ready) void askAgain.send(targets, ids);
  };
  let said = "";
  if (sending) said = "Sending\u2026";
  else if (stop !== null) said = stop;
  else if (free.length === 0) said = "None of these terminals can take a message.";
  else if (results.size > 0 && (same || text === "")) said = totals(results.values());
  return (
    <form
      className="kb-compare__ask"
      data-testid="compare-ask"
      aria-label="Ask all again"
      onSubmit={(e) => {
        e.preventDefault();
        send();
      }}
    >
      <ManyField
        testId="compare-ask-text"
        label="Ask all again"
        placeholder="Ask all again"
        hintId={hintId}
        rows={1}
        text={text}
        readOnly={sending}
        phone={phone}
        onText={askAgain.setText}
        onSend={send}
        onEscape={onLeave}
      />
      <button type="submit" className="kb-many__btn kb-many__btn--send" data-testid="compare-ask-send" aria-disabled={!ready || undefined}>
        {again ? `Try again (${targets.length})` : targets.length === ids.length ? `Ask all ${ids.length}` : `Ask ${targets.length} of ${ids.length}`}
      </button>
      <p className="kb-many__said" role="status" data-testid="compare-ask-said">
        {said}
      </p>
      <p className="kb-many__hint kb-compare__hint" id={hintId}>
        {phone ? "Enter adds a new line. " : "Enter sends, Shift and Enter add a new line. "}
        kb writes only where the agent asks nothing and nobody typed in the last 20 seconds. It cannot see an older
        text in an input line: your message would be added to it.
      </p>
    </form>
  );
}
