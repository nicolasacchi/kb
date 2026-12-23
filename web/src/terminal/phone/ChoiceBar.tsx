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
// A press names the question the bar shows (`expect`), and the daemon compares it with what the session asks in
// the request that writes the keys: a question that changed gets nothing. Enter takes whatever the program has
// marked, so it carries the words of that option, read off the live screen, and the daemon checks the mark too;
// with no mark to be seen there is no Enter, and the bar says so: the terminal is right above it. A prompt of
// several questions takes one answer after the other here (`repeat`), unlike an answer from a list.
//
// PHUI-TERM: ONE 52 px row (a 2 px warn rule, a one-line caption that ellipsizes, the 44 px keys). A truncated
// caption stays whole in the DOM and is the group's accessible description, so nothing is lost to the ellipsis.

import { useContext, useId, useState } from "react";
import { QueryClientContext } from "@tanstack/react-query";
import { Icon } from "@kb/ui/icons";
import { LIVE_SESSIONS_KEY, useLiveSessions } from "../../hooks/useLiveSessions";
import { toast } from "../../lib/toast";
import { MOVED_COPY, answerKeys, expectOf, isDigit, naming } from "../answer/answerModel";
import { choiceKeysFor, type ChoiceButton } from "./choiceKeys";
import { DriveError, PROMPT_CHANGED_TYPE, SELECTION_MOVED_TYPE, sendKeys, type Drive } from "./driveApi";
import { useMarkedOption, type ScreenTerm } from "./useMarkedOption";

export interface ChoiceBarProps {
  drive: Drive;
  /** The terminal on the screen above: where the marked option is read. Without it Enter is not offered. */
  term?: ScreenTerm | null;
  /** A choice pick went to the session. */
  onTyped?: () => void;
}

export const STALE_PROMPT_COPY = "The prompt changed. Check it and answer again.";
export const UNMARKED_HINT = "The selection cannot be seen. Answer in the terminal.";

export function ChoiceBar({ drive, term = null, onTyped }: ChoiceBarProps) {
  const { rows } = useLiveSessions();
  const qc = useContext(QueryClientContext);
  const [more, setMore] = useState(false);
  const captionId = useId();
  const row = rows.find((r) => r.term === drive.termId && r.blocked);
  const plan = row ? choiceKeysFor(drive.harness, row.request) : null;
  const bySelection = plan !== null && plan.mode === "keys" && !plan.buttons.some(isDigit);
  const marked = useMarkedOption(term, bySelection);
  if (!row || plan === null) return null;

  const send = async (b: ChoiceButton): Promise<void> => {
    const expect = expectOf(row);
    if (expect === null) {
      toast.err("Could not check the prompt. Nothing was sent.");
      return;
    }
    try {
      const r = await sendKeys(drive, b.seq, { ...naming(expect, b, marked), repeat: true });
      if (r.kind === "sent") onTyped?.();
    } catch (e: unknown) {
      const type = e instanceof DriveError ? e.type : null;
      if (type === PROMPT_CHANGED_TYPE) {
        void qc?.invalidateQueries({ queryKey: LIVE_SESSIONS_KEY });
        toast.err(STALE_PROMPT_COPY);
      } else if (type === SELECTION_MOVED_TYPE) toast.err(MOVED_COPY);
      else toast.err(e instanceof DriveError ? e.detail : "Could not reach the terminal");
    }
  };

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
        aria-label={b.aria}
        title={b.aria}
        onPointerDown={(e) => {
          e.preventDefault();
          void send(b);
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
  const keys = answerKeys(plan, marked);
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
        {`Waiting on you: ${waitingOn}`}
      </div>
      {plan.mode === "keys" ? (
        <>
          <div className="kb-drive__keys">
            {lead.map(btn)}
            {more ? plan.more.map(btn) : null}
            {plan.more.length > 0 ? (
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
          {bySelection && marked === null ? (
            <p className="kb-drive__choice-hint" data-testid="kb-drive-choice-hint">
              {UNMARKED_HINT}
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
