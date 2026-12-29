// CONVNEED — the needs-you banner of the open terminal. Derived from the shared
// live-status query (blocked flag, tool, reason) and, only while blocked, the
// shared Conversation query (the pending ask). No new fetch, route, stream or
// poll; nothing is read from terminal bytes. Text is rendered as text nodes.
// The banner is state, not an event: it unmounts the moment the session is no
// longer blocked. On a phone (PHONEMIN) it starts as ONE compact line and may be
// dismissed for that one ask (browser memory only); it is out of sight while the
// conversation view or the More sheet is open (needsYou.css). DK-TERM-B: the desktop banner is
// the same ONE line, drawn by the shared `Notice` ("Question - first line", Show,
// Show in Conversation); Show opens the full card in flow below it. Desktop cannot
// be dismissed. No xterm import.

import { useState, type ReactElement } from "react";
import { Icon } from "@kb/ui/icons";
import { Notice } from "@kb/ui/Notice";
import { usePhonePanel } from "../../hooks/useIsMobile";
import { useConversation } from "../../hooks/useConversation";
import { useLiveSessions } from "../../hooks/useLiveSessions";
import { useSnoozedRows } from "../../hooks/useSnoozedRows";
import { useTermRail } from "../rail/context";
import { NEEDS_KIND_LABEL, askedByLine, deriveNeeds, firstLine, needsKey, type NeedsSource, type NeedsYou } from "./needsYou";
import "./needsYou.css";

export const FRESH_CAPTURE = "From the last capture";
export const FRESH_REQUEST = "Reported live by the session";
export const FRESH_PENDING = "Question text appears after the next capture";

const FRESH: Record<NeedsSource, string> = {
  capture: FRESH_CAPTURE,
  request: FRESH_REQUEST,
  beat: FRESH_PENDING,
  none: FRESH_PENDING,
};

/** Asks the operator dismissed on a phone, by `needsKey`. Module memory: gone on reload, never stored. */
const dismissed = new Set<string>();

/** Test hook: forget every dismissal. */
export function resetNeedsDismissedForTests(): void {
  dismissed.clear();
}

function Body({ needs }: { needs: NeedsYou }): ReactElement {
  return (
    <div className="kb-needs__main">
      <p className="kb-needs__label">
        <span>{NEEDS_KIND_LABEL[needs.kind]}</span>
        {needs.askedBy ? (
          <span className="kb-needs__tool" data-testid="needs-you-asker">
            {askedByLine(needs.askedBy, needs.tool)}
          </span>
        ) : needs.tool ? (
          <span className="kb-needs__tool" data-testid="needs-you-tool">
            {needs.tool}
          </span>
        ) : null}
      </p>
      <p className="kb-needs__text" data-testid="needs-you-text">
        {needs.text}
      </p>
      {needs.options.length > 0 ? (
        <p className="kb-needs__opts" data-testid="needs-you-options">
          {needs.options.join(" / ")}
        </p>
      ) : null}
      {needs.lastLine ? (
        <p className="kb-needs__last" data-testid="needs-you-last">
          {needs.lastLine}
        </p>
      ) : null}
      <p className="kb-needs__fresh" data-testid="needs-you-fresh">
        {FRESH[needs.source]}
      </p>
    </div>
  );
}

export function NeedsYouBanner({ onJump }: { onJump: () => void }): ReactElement | null {
  // BINDFIX: a presumed (hinted) session never raises the banner: a guessed "needs you" is worse than none.
  const { sid: railSid, presumed } = useTermRail();
  const phone = usePhonePanel();
  // The ask whose full card is open (phone); a different ask starts collapsed again.
  const [openKey, setOpenKey] = useState<string | null>(null);
  const [, bump] = useState(0);
  const sid = presumed ? undefined : railSid;
  // SNOOZE: no banner while the bound session is snoozed; it returns on wake.
  const { attentionRows } = useSnoozedRows(useLiveSessions().rows);
  const row = sid ? attentionRows.find((r) => r.session_id === sid) : undefined;
  const blocked = row?.blocked === true;
  const conv = useConversation(blocked ? sid : undefined);
  const needs = deriveNeeds(blocked ? row : undefined, conv.data);
  if (!needs) return null;
  const common = {
    "aria-label": "Needs you",
    "data-testid": "needs-you",
    "data-kind": needs.kind,
    "data-source": needs.source,
  } as const;
  const jump = (
    <button type="button" className="kb-needs__jump" data-testid="needs-you-jump" onClick={onJump}>
      Show in Conversation
    </button>
  );
  if (!phone || !sid) {
    const deskKey = needsKey(needs, sid ?? "");
    const open = openKey === deskKey;
    const deskLine = firstLine(needs.text);
    return (
      <div className="kb-needs-desk">
        <Notice
          tone="warn"
          className="kb-needs-desk__strip"
          attrs={{ ...common, "data-expanded": open ? "1" : "0" }}
          actions={
            <>
              <button
                type="button"
                className="kb-needs__dbtn"
                data-testid="needs-you-toggle"
                aria-expanded={open}
                onClick={() => setOpenKey(open ? null : deskKey)}
              >
                {open ? "Hide" : "Show"}
              </button>
              <button type="button" className="kb-needs__dbtn kb-needs__dbtn--go" data-testid="needs-you-jump" onClick={onJump}>
                Show in Conversation
              </button>
            </>
          }
        >
          <span data-testid="needs-you-line">
            <span className="kb-needs__line-kind">{NEEDS_KIND_LABEL[needs.kind]}</span>
            {needs.askedBy ? <span className="kb-needs__line-text"> · {askedByLine(needs.askedBy, needs.tool)}</span> : null}
            {deskLine ? <span className="kb-needs__line-text"> · {deskLine}</span> : null}
          </span>
        </Notice>
        {open ? (
          <section className="kb-needs kb-needs--card" aria-label="Needs you, details">
            <Body needs={needs} />
          </section>
        ) : null}
      </div>
    );
  }
  const key = needsKey(needs, sid);
  if (dismissed.has(key)) return null;
  const expanded = openKey === key;
  const line = firstLine(needs.text);
  return (
    <section className="kb-needs kb-needs--phone" data-expanded={expanded ? "1" : "0"} {...common}>
      <div className="kb-needs__bar">
        <p className="kb-needs__line" data-testid="needs-you-line">
          <span className="kb-needs__line-kind">{NEEDS_KIND_LABEL[needs.kind]}</span>
          {needs.askedBy ? <span className="kb-needs__line-text"> · {askedByLine(needs.askedBy, needs.tool)}</span> : null}
          {line ? <span className="kb-needs__line-text"> · {line}</span> : null}
        </p>
        <button
          type="button"
          className="kb-needs__btn"
          data-testid="needs-you-toggle"
          aria-expanded={expanded}
          onClick={() => setOpenKey(expanded ? null : key)}
        >
          {expanded ? "Hide" : "Show"}
        </button>
        <button
          type="button"
          className="kb-needs__btn kb-needs__btn--icon"
          data-testid="needs-you-dismiss"
          aria-label="Dismiss this notice"
          title="Dismiss"
          onClick={() => {
            dismissed.add(key);
            bump((n) => n + 1);
          }}
        >
          <Icon.X aria-hidden="true" />
        </button>
      </div>
      {expanded ? (
        <>
          <Body needs={needs} />
          {jump}
        </>
      ) : null}
    </section>
  );
}
