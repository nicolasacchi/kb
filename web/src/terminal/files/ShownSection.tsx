// FILESTAB — "Shown by this session": the documents the agent wrote into kb, a `kb desk` draft above all, to be
// opened there. The Knowledge tab lists the same rows among the memories and shares the query; here a memory is left
// out, and so are the pages about kept files, which have a list of their own.

import type { ReactElement } from "react";
import { StateCard } from "@kb/ui/StateCard";
import type { SessionMemoryHit } from "../../api/generated/SessionMemoryHit";
import { knownIdentity } from "../../hooks/useArtifactHost";
import { useKbs } from "../../hooks/useKbs";
import { artifactHref } from "../../lib/artifactHref";
import { PresumedCaption } from "../BindingChip";
import { useTermRail } from "../rail/context";
import { useKnowledgeMemories } from "../rail/knowledge/useKnowledge";
import { isDocument } from "../review/seeApi";
import { displayName } from "./displayName";
import { RowList, When } from "./railShared";

/** Where `kb desk` puts a draft, in whatever corpus. */
const isDraft = (d: SessionMemoryHit): boolean => d.source_relative.startsWith("handoff/");

const NO_DOCS: readonly SessionMemoryHit[] = [];

function Documents({ sid }: { sid: string }): ReactElement {
  const q = useKnowledgeMemories(sid);
  const lane = q.data;
  const docs = lane?.kind === "ok" && Array.isArray(lane.data.memories) ? lane.data.memories.filter(isDocument) : NO_DOCS;
  // Which corpora hold memories: nothing is shown before that is known.
  const kbs = useKbs({ enabled: docs.length > 0 });
  const failed = lane === undefined ? q.isError : docs.length > 0 && kbs.data === undefined && kbs.isError;
  if (failed) {
    const retry = (): void => void (lane === undefined ? q.refetch() : kbs.refetch());
    return <StateCard kind="degraded" size="inline" title="Could not list what this session showed" actions={[{ label: "Retry", key: "retry", onClick: retry }]} />;
  }
  if (lane === undefined || (docs.length > 0 && kbs.data === undefined)) return <StateCard kind="loading" size="inline" title="Loading what this session showed" />;
  const memories = new Set((kbs.data ?? []).filter((k) => k.memory_scope != null).map((k) => k.name));
  const files = knownIdentity()?.terminal?.files?.kb;
  const shown = docs.filter((d) => d.kb !== files && (isDraft(d) || !memories.has(d.kb)));
  if (shown.length === 0) return <StateCard kind="empty" size="inline" title="Nothing yet. The agent can show you a page or a note with kb desk." />;
  return (
    <RowList
      items={shown}
      what="documents"
      row={(d) => (
        <li key={`${d.kb}/${d.id}`} className="kb-filesrail__row" data-testid="shown-row">
          <div className="kb-filesrail__rowhead">
            <a className="kb-filesrail__link" data-act="shown-open" href={artifactHref(d.kb, d.source_relative)} target="_blank" rel="noreferrer noopener">
              {displayName(d.title)}
            </a>
            <span className="kb-filesrail__meta">
              {displayName(d.kb)}
              {isDraft(d) ? " · draft" : ""} <When unix={d.mtime_unix ?? 0} />
            </span>
          </div>
        </li>
      )}
    />
  );
}

export function ShownSection(): ReactElement {
  const { sid, presumed } = useTermRail();
  return (
    <section className="kb-filesrail__section" aria-label="Shown by this session" data-testid="files-shown">
      <h3 className="kb-filesrail__h">Shown by this session</h3>
      {presumed && sid ? <PresumedCaption className="kb-filesrail__hint" /> : null}
      {sid ? <Documents sid={sid} /> : <StateCard kind="empty" size="inline" title="No session linked yet" />}
    </section>
  );
}
