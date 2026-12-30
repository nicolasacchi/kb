import { useState } from "react";
import { Link } from "react-router-dom";
import { LoadingRows } from "@kb/ui/LoadingRows";
import { PanelRows, PanelSection } from "@kb/ui/SidePanel";
import {
  addMemoryLink,
  removeMemoryLink,
  type RecallHit,
} from "../api/client";
import { artifactHref } from "../lib/artifactHref";
import { useRelatedMemories } from "../hooks/useRelatedMemories";
import { toast } from "../lib/toast";
import { ScoreExplain, fmtScore } from "./ScoreExplain";

// W1.reader — Batch-1's recall decomposition (rank/rel/decay/age_days) is on
// the wire but not yet in the regenerated `RecallHit` ts-rs bindings in this
// tree (the server phase's `just types` hasn't landed here). Additive +
// intersected at the use site below; every read is guarded (an old cached
// response, staleTime: Infinity, may simply lack them) so the row falls back
// to the plain salience label rather than rendering a half-built popover.
type RecallHitScoreExt = {
  rank?: number | null;
  rel?: number | null;
  decay?: number | null;
  age_days?: number | null;
};

/// Memories that may have to do with this document: the recall for its title
/// and summary (the shared `useRelatedMemories`, refreshed by the SSE bridge).
/// A row's button pins the memory to this kb or takes the pin away; a global
/// memory shows here without one.
export default function RelatedMemoriesPanel({
  kb,
  query,
}: {
  kb: string;
  query?: string;
}) {
  const { hits, loading, error, refresh } = useRelatedMemories(kb, query);
  return (
    <PanelSection
      title="Related memories"
      note={hits.length > 0 ? hits.length : undefined}
      action={
        <Link className="kb-panel__btn kb-panel__btn--quiet" to={`/memory?kb=${encodeURIComponent(kb)}`}>
          All memories
        </Link>
      }
    >
      {loading ? (
        <LoadingRows rows={3} rowHeight="64px" label="Loading the memories" />
      ) : error ? (
        <div className="kb-panel__tools" role="alert">
          <span className="kb-panel__err">The memories could not be loaded.</span>
          <button type="button" className="kb-panel__btn" onClick={refresh}>
            Try again
          </button>
        </div>
      ) : hits.length === 0 ? (
        <p className="kb-panel__hint">No memory for this document.</p>
      ) : (
        <PanelRows
          items={hits}
          what="memories"
          row={(h) => <RelatedMemoryRow key={`${h.kb}:${h.id}`} h={h} forKb={kb} onChanged={refresh} />}
        />
      )}
    </PanelSection>
  );
}

function RelatedMemoryRow({
  h,
  forKb,
  onChanged,
}: {
  h: RecallHit;
  forKb: string;
  onChanged: () => void;
}) {
  const [busy, setBusy] = useState(false);
  const linked = (h.linked_kbs ?? []).includes(forKb);
  // The memory is "implicit" here when it's only visible because of
  // the `*` sentinel. Explicit link = the user already pinned it to
  // this kb; the action then flips to "unpin from this kb".
  const explicitToThisKb = linked && !!h.global ? true : linked;

  const toggle = async () => {
    setBusy(true);
    try {
      if (explicitToThisKb) {
        await removeMemoryLink(h.kb, h.id, forKb);
      } else {
        await addMemoryLink(h.kb, h.id, forKb);
      }
      onChanged();
    } catch (e) {
      toast.err(`could not ${explicitToThisKb ? "unpin" : "pin"} the memory: ${e instanceof Error ? e.message : String(e)}`);
    } finally {
      setBusy(false);
    }
  };

  return (
    <li className="kb-panel__row">
      <Link className="kb-panel__name" to={artifactHref(h.kb, h.source_relative)}>
        {h.title}
      </Link>
      {h.summary && (
        <span className="kb-panel__meta kb-pinsp__clamp" title={h.summary}>
          {h.summary}
        </span>
      )}
      <div className="kb-panel__tools">
        <span className="kb-panel__meta">
          {h.kb}
          {h.global && ", global"}
        </span>
        <RecallScoreChip h={h} />
        <button type="button" className="kb-panel__btn kb-panel__btn--quiet kb-pinsp__pin" onClick={toggle} disabled={busy}>
          {explicitToThisKb ? "Unpin" : `Pin to ${forKb}`}
        </button>
      </div>
    </li>
  );
}

/// W1.reader — the recall score decomposition (invariant #10:
/// rank-position × salience × decay, deterministic + LLM-free). Renders the
/// shared `ScoreExplain` chip when the wire carries the decomposed terms;
/// falls back to the old plain "sal N.NN" label otherwise (an in-flight
/// response cached before the server phase shipped rank/rel/decay/age_days,
/// or the corpus-wide recall path that doesn't compute them).
function RecallScoreChip({ h }: { h: RecallHit }) {
  const ext = h as RecallHit & RecallHitScoreExt;
  const hasDecomposition =
    typeof ext.rank === "number" &&
    typeof ext.rel === "number" &&
    typeof ext.decay === "number";
  if (!hasDecomposition) {
    return <span className="kb-panel__meta">sal {h.salience.toFixed(2)}</span>;
  }
  const ageLabel = typeof ext.age_days === "number" ? `${ext.age_days}` : "?";
  return (
    <ScoreExplain
      label="recall score"
      total={h.score}
      terms={[
        { label: "relevance", value: ext.rel!, detail: `1/(60+${ext.rank})` },
        { label: "salience", value: h.salience },
        {
          label: "decay",
          value: ext.decay!,
          detail: `e^(-k·age), age ${ageLabel} d`,
        },
      ]}
      footnote="score = rel × salience × decay"
    >
      <span className="kb-panel__meta">score {fmtScore(h.score)}</span>
    </ScoreExplain>
  );
}
