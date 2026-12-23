// T18 — the choice bar: answers for a session that is waiting on the operator.
//
// Visible ONLY while the bound session is blocked, and "blocked" comes from
// beats alone (the shared live-sessions query: no new query, no new SSE kind,
// no polling) — never from the terminal's bytes. Hidden means it renders
// nothing at all, so it takes no layout. The AUTHORITATIVE check is on the
// server (`enter` refuses 409 while blocked); here Enter is a KEY, because
// answering a blocked dialog IS pressing Enter.
//
// OMPKEYS: what a button sends comes from the pure per-harness map (`choiceKeys.ts`); a harness/kind pair that
// was never observed renders the options as read-only text.
//
// How an answer goes is the list's (`answer/useAnswer.ts`): it names the prompt the daemon read off the screen, and
// goes only while that prompt is still there. Where the daemon sees none there is no answer key, and the bar says
// so: the terminal is right above it, and the key bar below has every key.
//
// PHUI-TERM: ONE 52 px row (a 2 px warn rule, a one-line caption that ellipsizes, the 44 px keys). A truncated
// caption stays whole in the DOM and is the group's accessible description, so nothing is lost to the ellipsis.

import { useId, useState } from "react";
import { Icon } from "@kb/ui/icons";
import { useLiveSessions } from "../../hooks/useLiveSessions";
import type { LiveStatusRow } from "../../api/sessions";
import { isDigit } from "../answer/answerModel";
import { useAnswer } from "../answer/useAnswer";
import { requestKey, type ChoiceButton } from "./choiceKeys";
import type { Drive } from "./driveApi";

export interface ChoiceBarProps {
  drive: Drive;
  /** A choice pick went to the session. */
  onTyped?: () => void;
}

export function ChoiceBar({ drive, onTyped }: ChoiceBarProps) {
  const { rows } = useLiveSessions();
  const row = rows.find((r) => r.term === drive.termId && r.blocked);
  return row ? <Bar drive={drive} row={row} onTyped={onTyped} /> : null;
}

function Bar({ drive, row, onTyped }: ChoiceBarProps & { row: LiveStatusRow }) {
  const [more, setMore] = useState(false);
  const captionId = useId();
  const answer = useAnswer(drive, { live: row, key: requestKey(row) }, onTyped);
  const { plan, keys } = answer;

  const icons = { ArrowUp: Icon.ArrowUp, ArrowDown: Icon.ArrowDown } as const;
  const btn = (b: ChoiceButton) => {
    const G = b.icon === "ArrowUp" || b.icon === "ArrowDown" ? icons[b.icon] : null;
    return (
      <button
        key={b.id}
        type="button"
        tabIndex={-1}
        className="kb-drive__key kb-drive__key--choice"
        data-testid={`kb-drive-choice-${b.id}`}
        aria-disabled={answer.off}
        aria-label={b.aria}
        title={b.aria}
        onPointerDown={(e) => {
          e.preventDefault();
          answer.press(b);
        }}
        onMouseDown={(e) => e.preventDefault()}
      >
        {G ? <G aria-hidden="true" /> : b.label}
      </button>
    );
  };

  const waitingOn = row.blocked_tool ?? row.detail_reason ?? "a prompt";
  const optionList = (options: string[]) =>
    options.length === 0 ? null : (
      <ol className="kb-drive__choice-options" data-testid="kb-drive-choice-options" aria-label="Options">
        {options.map((o, i) => (
          <li key={`${i}-${o}`}>{o}</li>
        ))}
      </ol>
    );

  // The digits (and 5-9 behind the disclosure) lead; the rest follow, the same order the bar always had.
  const lead = keys.filter(isDigit);
  const rest = keys.filter((b) => !isDigit(b));
  return (
    <div
      className="kb-drive__choice"
      data-testid="kb-drive-choicebar"
      data-mode={plan.mode}
      role="group"
      aria-label="Answer the prompt"
      aria-describedby={captionId}
    >
      <div id={captionId} className="kb-drive__choice-caption" data-testid="kb-drive-choice-caption" role="status">
        {answer.busy ? answer.note : `Waiting on you: ${waitingOn}`}
      </div>
      {plan.mode === "keys" ? (
        <>
          <div className="kb-drive__keys">
            {lead.map(btn)}
            {more ? answer.more.map(btn) : null}
            {answer.more.length > 0 ? (
              <button
                type="button"
                tabIndex={-1}
                className="kb-drive__key"
                data-testid="kb-drive-choice-more"
                aria-expanded={more}
                aria-label={more ? "Fewer choices" : "More choices"}
                title={more ? "Fewer choices" : "More choices"}
                onPointerDown={(e) => {
                  e.preventDefault();
                  setMore((v) => !v);
                }}
                onMouseDown={(e) => e.preventDefault()}
              >
                {more ? <Icon.Minus aria-hidden="true" /> : "5-9"}
              </button>
            ) : null}
            {rest.map(btn)}
          </div>
          {optionList(plan.options)}
          {!answer.busy && answer.note !== "" ? (
            <p className="kb-drive__choice-hint" data-testid="kb-drive-choice-hint">
              {answer.note}
            </p>
          ) : null}
        </>
      ) : (
        <div className="kb-drive__choice-readonly" data-testid="kb-drive-choice-readonly">
          {optionList(plan.options)}
          <p className="kb-drive__choice-hint" data-testid="kb-drive-choice-hint">
            {plan.hint}
          </p>
        </div>
      )}
    </div>
  );
}
