// T18 — the choice bar: answers for a session that is waiting on the operator.
//
// Visible ONLY while the bound session is blocked, and "blocked" comes from
// beats alone (the shared live-sessions query: no new query, no new SSE kind,
// no polling) — never from the terminal's bytes. Hidden means it renders
// nothing at all, so it takes no layout. The AUTHORITATIVE check is on the
// server (`enter` refuses 409 while blocked); here Enter is a KEY, because
// answering a blocked dialog IS pressing Enter.
//
// PHUI-TERM: ONE 52 px row (a 2 px warn rule, a one-line caption that ellipsizes, the 44 px keys). A truncated
// caption stays whole in the DOM and is the group's accessible description, so nothing is lost to the ellipsis.

import { useId, useState } from "react";
import { Icon } from "@kb/ui/icons";
import { useLiveSessions } from "../../hooks/useLiveSessions";
import { toast } from "../../lib/toast";
import { DriveError, sendKey, type Drive } from "./driveApi";
import { CHOICE_ACTIONS, CHOICE_DIGITS_MORE, CHOICE_DIGITS_PRIMARY, type KeyName } from "./keys";

export interface ChoiceBarProps {
  drive: Drive;
  /** A choice pick answers the prompt: it reports `submit` (CVTYPE). */
  onTyped?: (submit?: boolean) => void;
}

export function ChoiceBar({ drive, onTyped }: ChoiceBarProps) {
  const { rows } = useLiveSessions();
  const [more, setMore] = useState(false);
  const captionId = useId();
  const row = rows.find((r) => r.term === drive.termId);
  if (!row || !row.blocked) return null;

  const send = (key: KeyName): void => {
    sendKey(drive, key).then(
      (r) => {
        if (r.kind === "sent") onTyped?.(true);
      },
      (e: unknown) => toast.err(e instanceof DriveError ? e.detail : "Could not reach the terminal"),
    );
  };

  const icons = { ArrowUp: Icon.ArrowUp, ArrowDown: Icon.ArrowDown, Enter: Icon.Enter } as const;
  const btn = (key: KeyName, label: string, aria: string, icon?: keyof typeof icons) => {
    const G = icon ? icons[icon] : null;
    return (
      <button
        key={key}
        type="button"
        tabIndex={-1}
        className="kb-drive__key kb-drive__key--choice"
        data-testid={`kb-drive-choice-${key}`}
        aria-label={aria}
        title={aria}
        onPointerDown={(e) => {
          e.preventDefault();
          send(key);
        }}
        onMouseDown={(e) => e.preventDefault()}
      >
        {G ? <G aria-hidden="true" /> : label}
      </button>
    );
  };

  const waitingOn = row.blocked_tool ?? row.detail_reason ?? "a prompt";
  return (
    <div
      className="kb-drive__choice"
      data-testid="kb-drive-choicebar"
      role="group"
      aria-label="Answer the prompt"
      aria-describedby={captionId}
    >
      <div id={captionId} className="kb-drive__choice-caption" data-testid="kb-drive-choice-caption" role="status">
        {`Waiting on you: ${waitingOn}`}
      </div>
      <div className="kb-drive__keys">
        {CHOICE_DIGITS_PRIMARY.map((k) => btn(k, k, `Choose ${k}`))}
        {more ? CHOICE_DIGITS_MORE.map((k) => btn(k, k, `Choose ${k}`)) : null}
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
        {CHOICE_ACTIONS.map((k) => btn(k.name, k.label, k.aria, k.icon === "ArrowUp" || k.icon === "ArrowDown" || k.icon === "Enter" ? k.icon : undefined))}
      </div>
    </div>
  );
}
