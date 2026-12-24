// One message to several terminals: the button that starts the choice, and the line at the bottom with the text.

import { useId, type ReactElement, type Ref } from "react";
import type { HubRow } from "../hub/termHub";
import { canChoose, totals } from "./manyModel";
import { leaveMany, openMany, sameMessage, sendMany, setManyText, useMany } from "./manyStore";
import "./many.css";

/** The desktop header's button. A phone has it in the header's More sheet. */
export function ManyDoor({ innerRef }: { innerRef: Ref<HTMLButtonElement> }): ReactElement {
  const on = useMany((s) => s.on);
  return (
    <button
      ref={innerRef}
      type="button"
      className="kb-many__door"
      data-testid="many-open"
      aria-pressed={on}
      onClick={() => (on ? leaveMany() : openMany())}
    >
      Send to several
    </button>
  );
}

export function ManyBar({
  rows,
  shown,
  phone,
  onLeave,
}: {
  /** Every terminal: a filter does not take a choice back. */
  rows: readonly HubRow[];
  /** Those the filter shows. */
  shown: readonly HubRow[];
  phone: boolean;
  /** The choice was left from here: this line is about to go, and the focus in it. */
  onLeave: () => void;
}): ReactElement {
  const many = useMany((s) => s);
  const { text, chosen, results, sending, stop } = many;
  const hintId = useId();
  const isTarget = (r: HubRow): boolean => chosen.has(r.term.id) && canChoose(r);
  const targets = rows.filter(isTarget);
  const unseen = targets.length - shown.filter(isTarget).length;
  const same = sameMessage(many);
  const again = same && targets.length > 0 && targets.every((r) => results.get(r.term.id)?.kind === "refused");
  const ready = !sending && targets.length > 0 && text.trim() !== "";
  const send = (): void => {
    if (ready) void sendMany(targets);
  };
  const leave = (): void => {
    if (leaveMany()) onLeave();
  };
  const said = sending ? "Sending\u2026" : (stop ?? (results.size > 0 && (same || text === "") ? totals(results.values()) : ""));
  return (
    <form
      className="kb-many"
      data-testid="many-bar"
      aria-label="Send to several terminals"
      onSubmit={(e) => {
        e.preventDefault();
        send();
      }}
    >
      <p className="kb-many__count" data-testid="many-count">
        {targets.length === 0 ? "Choose the terminals that get the message." : `${targets.length} chosen${unseen > 0 ? `, ${unseen} not in this view` : ""}`}
      </p>
      <textarea
        className="kb-many__text"
        data-testid="many-text"
        aria-label="Message to the chosen terminals"
        aria-describedby={hintId}
        placeholder="Message"
        rows={2}
        enterKeyHint={phone ? "enter" : "send"}
        spellCheck
        value={text}
        readOnly={sending}
        onChange={(e) => setManyText(e.target.value)}
        onKeyDown={(e) => {
          // A key that chooses a word of an input method is not meant for the page.
          if (e.nativeEvent.isComposing) return;
          if (e.key === "Escape") {
            e.preventDefault();
            e.stopPropagation();
            leave();
            return;
          }
          // As in the composer: on a phone's keyboard, which has no Shift+Enter, Enter is a new line.
          const plain = !phone && !e.shiftKey && !e.altKey;
          if (e.key !== "Enter" || !(e.ctrlKey || e.metaKey || plain)) return;
          e.preventDefault();
          // A held Enter must not try the refused ones again by itself.
          if (!e.repeat) send();
        }}
      />
      <div className="kb-many__btns">
        <button type="button" className="kb-many__btn" data-testid="many-cancel" aria-disabled={sending || undefined} onClick={leave}>
          Cancel
        </button>
        <button type="submit" className="kb-many__btn kb-many__btn--send" data-testid="many-send" aria-disabled={!ready || undefined}>
          {again ? `Try again (${targets.length})` : targets.length > 0 ? `Send to ${targets.length}` : "Send"}
        </button>
      </div>
      <p className="kb-many__said" role="status" data-testid="many-said">
        {said}
      </p>
      <p className="kb-many__hint" id={hintId}>
        {phone ? "Enter adds a new line. " : "Enter sends, Shift and Enter add a new line. "}
        kb writes only where the agent asks nothing and nobody typed in the last 20 seconds. It cannot see an older
        text in an input line: your message would be added to it.
      </p>
    </form>
  );
}
