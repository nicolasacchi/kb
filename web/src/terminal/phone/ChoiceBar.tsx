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
// was never observed renders the options as read-only text. A press re-reads the live row when its turn comes,
// after the input made before it, and sends only if the request this bar was rendered from is still the current one.
//
// PHUI-TERM: ONE 52 px row (a 2 px warn rule, a one-line caption that ellipsizes, the 44 px keys). A truncated
// caption stays whole in the DOM and is the group's accessible description, so nothing is lost to the ellipsis.

import { useContext, useId, useState } from "react";
import { QueryClientContext } from "@tanstack/react-query";
import { Icon } from "@kb/ui/icons";
import { fetchLiveStatus } from "../../api/sessions";
import { LIVE_SESSIONS_KEY, useLiveSessions } from "../../hooks/useLiveSessions";
import { toast } from "../../lib/toast";
import { tellOnce } from "../inputLine";
import { choiceKeysFor, requestKey, type ChoiceButton } from "./choiceKeys";
import { DriveError, sendKeys, type Drive } from "./driveApi";

export interface ChoiceBarProps {
  drive: Drive;
  /** A choice pick went to the session. */
  onTyped?: () => void;
}

export const STALE_PROMPT_COPY = "The prompt changed. Check it and answer again.";

export function ChoiceBar({ drive, onTyped }: ChoiceBarProps) {
  const { rows } = useLiveSessions();
  const qc = useContext(QueryClientContext);
  const [more, setMore] = useState(false);
  const captionId = useId();
  const row = rows.find((r) => r.term === drive.termId);
  if (!row || !row.blocked) return null;

  const plan = choiceKeysFor(drive.harness, row.request);
  const renderedFrom = requestKey(row);

  const stillAsked = async (): Promise<boolean> => {
    const fresh = await fetchLiveStatus().catch(() => {
      throw new DriveError(0, null, "Could not check the prompt. Nothing was sent.");
    });
    const cur = fresh.find((r) => r.term === drive.termId);
    return cur !== undefined && cur.blocked && requestKey(cur) === renderedFrom;
  };

  const send = async (b: ChoiceButton): Promise<void> => {
    try {
      const r = await sendKeys(drive, b.seq, stillAsked);
      if (r.kind === "sent") onTyped?.();
      if (r.kind === "stale") {
        void qc?.invalidateQueries({ queryKey: LIVE_SESSIONS_KEY });
        toast.err(STALE_PROMPT_COPY);
      }
    } catch (e: unknown) {
      if (tellOnce(e)) toast.err(e instanceof DriveError ? e.detail : "Could not reach the terminal");
    }
  };

  const icons = { ArrowUp: Icon.ArrowUp, ArrowDown: Icon.ArrowDown, Enter: Icon.Enter } as const;
  const btn = (b: ChoiceButton) => {
    const G = b.icon === "ArrowUp" || b.icon === "ArrowDown" || b.icon === "Enter" ? icons[b.icon] : null;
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
  const lead = plan.mode === "keys" ? plan.buttons.filter((b) => /^[1-4]$/.test(b.id)) : [];
  const rest = plan.mode === "keys" ? plan.buttons.filter((b) => !/^[1-4]$/.test(b.id)) : [];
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
