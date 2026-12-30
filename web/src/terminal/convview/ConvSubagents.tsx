// SUBAG - the session's agents as the last save has them, in the Agents tab (`agents/LastSave.tsx`): one head
// line with the count (folded by default) and, while open, one card per subagent with a real link
// to its transcript and a "Show turns" toggle. The toggle is closed by default; opened, it draws
// that subagent's own turns under the card, read-only and in a bounded area that scrolls inside
// itself (ConvSubagentTurns, which asks for them only then). Every string is a text node.

import { useContext, useId, useMemo, useState, type ReactElement } from "react";
import { Icon } from "@kb/ui/icons";
import { useArtifactHostSuffix } from "../../hooks/useArtifactHost";
import { artifactOrigin } from "../../lib/artifactHost";
import { ConvIcon, ConvPhoneContext } from "./ConvIcon";
import { ConvSubagentTurns } from "./ConvSubagentTurns";
import { keepFocus } from "./ConvText";
import { EMPTY_CTX, type LinkCtx } from "./convLinks";
import {
  cardDigest,
  compactCount,
  countLabel,
  sessionTranscriptHref,
  sidecarTranscriptHref,
  stableCardIds,
  turnsSource,
  type SidecarReader,
  type SubagentCard,
} from "./convSubagents";
import "./convSubagents.css";

export interface ConvSubagentsProps {
  cards: readonly SubagentCard[];
  /** This session's own capture, where a sidecar transcript opens; null while it is not known. */
  reader: SidecarReader | null;
  /** This session's id: a sidecar's turns are read from its capture. Absent, a sidecar card offers no turns. */
  sessionId?: string;
  /** The main list's link context, so a path or a commit in a subagent's turns resolves as it does there. */
  linkCtx?: LinkCtx;
  /** Names the agent in the turns' copy tooltip, as in the main list. */
  harness?: string;
}

interface ListProps extends ConvSubagentsProps {
  id: string;
  phone: boolean;
}

/** Mounted only while the strip is open, so the artifact host suffix is read on demand. */
function SubagentList({ id, cards, reader, sessionId, linkCtx = EMPTY_CTX, harness, phone }: ListProps): ReactElement {
  const suffix = useArtifactHostSuffix();
  const sidecarHref = reader ? sidecarTranscriptHref(artifactOrigin(reader.artifactId, reader.kb, suffix)) : null;
  const iconPx = phone ? 18 : 14;
  // A card key carries its row index, so a row served before a card would close and remount it.
  // The list item and the open state hang on the card's stable id instead.
  const ids = useMemo(() => stableCardIds(cards), [cards]);
  // The cards whose turns are shown, by stable id. Folding the strip closes them all.
  const [shown, setShown] = useState<ReadonlySet<string>>(() => new Set());
  const toggleTurns = (cardId: string): void =>
    setShown((s) => {
      const n = new Set(s);
      if (!n.delete(cardId)) n.add(cardId);
      return n;
    });
  // While turns are shown the list takes more room (convSubagents.css).
  const reading = ids.some((cardId) => shown.has(cardId));
  return (
    <ul className="kb-convsub__list" id={id} data-testid="convview-subagents-list" {...(reading ? { "data-reading": "" } : {})}>
      {cards.map((c, i) => {
        const cardId = ids[i];
        const href = c.open.kind === "session" ? sessionTranscriptHref(c.open.sessionId) : sidecarHref;
        const source = turnsSource(c, sessionId);
        const turnsOpen = source !== null && shown.has(cardId);
        const turnsId = `${id}-turns-${i}`;
        return (
          <li
            key={cardId}
            className="kb-convsub__card"
            data-testid="convview-subagent"
            data-open={c.open.kind}
            {...(turnsOpen ? { "data-turns": "open" } : {})}
          >
            <span className="kb-convsub__name" data-testid="convview-subagent-name" title={c.name}>
              {c.name}
            </span>
            <span className="kb-convsub__facts">
              <span data-testid="convview-subagent-tools">{countLabel(c.toolCalls, "tool call")}</span>
              {c.errors > 0 ? (
                <span className="kb-convsub__err" data-testid="convview-subagent-errors">
                  {countLabel(c.errors, "error")}
                </span>
              ) : null}
              {c.tokens !== null ? (
                <span data-testid="convview-subagent-tokens" title={`${c.tokens} tokens`}>
                  {compactCount(c.tokens)} tokens
                </span>
              ) : null}
              {c.files !== null ? <span data-testid="convview-subagent-files">{countLabel(c.files, "file")}</span> : null}
            </span>
            {source || href ? (
              <span className="kb-convsub__acts">
                {source ? (
                  <button
                    type="button"
                    className="kb-convsub__toggle"
                    data-testid="convview-subagent-turns-toggle"
                    aria-expanded={turnsOpen}
                    aria-controls={turnsOpen ? turnsId : undefined}
                    aria-label={`${turnsOpen ? "Hide" : "Show"} turns of ${c.name}`}
                    onMouseDown={keepFocus}
                    onClick={() => toggleTurns(cardId)}
                  >
                    <ConvIcon name="chevron" phone={phone} />
                    {turnsOpen ? "Hide turns" : "Show turns"}
                  </button>
                ) : null}
                {href ? (
                  <a
                    className="kb-convsub__open"
                    data-testid="convview-subagent-open"
                    href={href}
                    target="_blank"
                    rel="noopener noreferrer"
                    aria-label={`Open transcript of ${c.name}`}
                    onMouseDown={keepFocus}
                  >
                    <Icon.OpenInReader width={iconPx} height={iconPx} aria-hidden="true" focusable={false} />
                    Open transcript
                  </a>
                ) : null}
              </span>
            ) : null}
            {turnsOpen && source ? (
              <ConvSubagentTurns
                id={turnsId}
                sessionId={source.sessionId}
                agent={source.agent}
                digest={source.agent !== null ? cardDigest(c) : null}
                name={c.name}
                linkCtx={linkCtx}
                harness={harness}
              />
            ) : null}
          </li>
        );
      })}
    </ul>
  );
}

export function ConvSubagents({ cards, reader, sessionId, linkCtx, harness }: ConvSubagentsProps): ReactElement | null {
  const [open, setOpen] = useState(false);
  const listId = useId();
  const phone = useContext(ConvPhoneContext);
  if (cards.length === 0) return null;
  return (
    <div className="kb-convsub" data-testid="convview-subagents" role="group" aria-label="Agents of the last save">
      <button
        type="button"
        className="kb-convsub__head"
        data-testid="convview-subagents-head"
        aria-expanded={open}
        aria-controls={open ? listId : undefined}
        onMouseDown={keepFocus}
        onClick={() => setOpen((v) => !v)}
      >
        <ConvIcon name="chevron" phone={phone} />
        <span className="kb-convsub__title">Agents</span>
        <span className="kb-convsub__count" data-testid="convview-subagents-count">
          {cards.length}
        </span>
      </button>
      {open ? (
        <SubagentList id={listId} cards={cards} reader={reader} sessionId={sessionId} linkCtx={linkCtx} harness={harness} phone={phone} />
      ) : null}
    </div>
  );
}
