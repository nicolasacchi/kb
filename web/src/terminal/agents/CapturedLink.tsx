// AGENTSUI - an agent that is running, or that ran a moment ago, can be in a capture of the session too. It is then
// one row, here and not in the Subagents strip, and keeps what the strip's card had: the link to its transcript.

import type { ReactElement } from "react";
import { Icon } from "@kb/ui/icons";
import type { TermAgent } from "../../api/generated/TermAgent";
import { useArtifactHostSuffix } from "../../hooks/useArtifactHost";
import { artifactOrigin } from "../../lib/artifactHost";
import { keepFocus } from "../convview/ConvText";
import { sessionTranscriptHref, sidecarTranscriptHref, type SidecarReader, type SubagentCard } from "../convview/convSubagents";
import { foldName } from "./agentsModel";

export interface CapturedLinkProps {
  agent: TermAgent;
  cards: readonly SubagentCard[] | undefined;
  reader: SidecarReader | null;
}

export function CapturedLink({ agent, cards, reader }: CapturedLinkProps): ReactElement | null {
  const names = new Set([agent.id, ...agent.earlier_ids].map(foldName));
  const card = cards?.find((c) => names.has(foldName(c.name)));
  if (card === undefined) return null;
  if (card.open.kind === "session") return <Open href={sessionTranscriptHref(card.open.sessionId)} name={agent.label} />;
  return reader === null ? null : <Sidecar reader={reader} name={agent.label} />;
}

function Sidecar({ reader, name }: { reader: SidecarReader; name: string }): ReactElement {
  const suffix = useArtifactHostSuffix();
  return <Open href={sidecarTranscriptHref(artifactOrigin(reader.artifactId, reader.kb, suffix))} name={name} />;
}

function Open({ href, name }: { href: string; name: string }): ReactElement {
  return (
    <a
      className="kb-agents__link"
      data-testid="agent-transcript"
      href={href}
      target="_blank"
      rel="noopener noreferrer"
      aria-label={`Open transcript of ${name}`}
      onMouseDown={keepFocus}
    >
      <Icon.OpenInReader width={14} height={14} aria-hidden="true" focusable={false} />
      Open transcript
    </a>
  );
}
