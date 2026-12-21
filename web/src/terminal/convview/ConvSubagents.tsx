// SUBAG - the session's subagents as a strip in the Conversation view's fixed chrome: one head
// line with the count (folded by default) and, while open, one card per subagent with a real link
// to its transcript. A subagent's own turns are never drawn here; every string is a text node.

import { useContext, useId, useState, type ReactElement } from "react";
import { Icon } from "@kb/ui/icons";
import { useArtifactHostSuffix } from "../../hooks/useArtifactHost";
import { artifactOrigin } from "../../lib/artifactHost";
import { ConvIcon, ConvPhoneContext } from "./ConvIcon";
import { keepFocus } from "./ConvText";
import {
  compactCount,
  countLabel,
  sessionTranscriptHref,
  sidecarTranscriptHref,
  type SidecarReader,
  type SubagentCard,
} from "./convSubagents";
import "./convSubagents.css";

export interface ConvSubagentsProps {
  cards: readonly SubagentCard[];
  /** This session's own capture, where a sidecar transcript opens; null while it is not known. */
  reader: SidecarReader | null;
}

interface ListProps extends ConvSubagentsProps {
  id: string;
  phone: boolean;
}

/** Mounted only while the strip is open, so the artifact host suffix is read on demand. */
function SubagentList({ id, cards, reader, phone }: ListProps): ReactElement {
  const suffix = useArtifactHostSuffix();
  const sidecarHref = reader ? sidecarTranscriptHref(artifactOrigin(reader.artifactId, reader.kb, suffix)) : null;
  const iconPx = phone ? 18 : 14;
  return (
    <ul className="kb-convsub__list" id={id} data-testid="convview-subagents-list">
      {cards.map((c) => {
        const href = c.open.kind === "session" ? sessionTranscriptHref(c.open.sessionId) : sidecarHref;
        return (
          <li key={c.key} className="kb-convsub__card" data-testid="convview-subagent" data-open={c.open.kind}>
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
          </li>
        );
      })}
    </ul>
  );
}

export function ConvSubagents({ cards, reader }: ConvSubagentsProps): ReactElement | null {
  const [open, setOpen] = useState(false);
  const listId = useId();
  const phone = useContext(ConvPhoneContext);
  if (cards.length === 0) return null;
  return (
    <div className="kb-convsub" data-testid="convview-subagents" role="group" aria-label="Subagents">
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
        <span className="kb-convsub__title">Subagents</span>
        <span className="kb-convsub__count" data-testid="convview-subagents-count">
          {cards.length}
        </span>
      </button>
      {open ? <SubagentList id={listId} cards={cards} reader={reader} phone={phone} /> : null}
    </div>
  );
}
