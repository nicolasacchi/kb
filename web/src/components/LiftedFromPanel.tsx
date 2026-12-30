import { Link } from "react-router-dom";
import { PanelRows, PanelSection } from "@kb/ui/SidePanel";
import { type MemoryFromRow } from "../api/client";
import { useMemoriesFrom } from "../hooks/useMemoriesFrom";

/// Memories somebody took from this very document (it is named as their
/// source), beside `RelatedMemoriesPanel`'s likely ones. Nothing while there is
/// none, or no answer. The rows carry no path of the memory itself, so each
/// leads to its corpus's memory page.
export default function LiftedFromPanel({
  kb,
  artifactId,
}: {
  kb: string;
  artifactId: string;
}) {
  const { rows } = useMemoriesFrom(kb, artifactId);
  if (rows.length === 0) return null;
  return (
    <PanelSection title="Memories taken from here" note={rows.length}>
      <PanelRows items={rows} what="memories" row={(r) => <LiftedFromRow key={`${r.kb}:${r.id}`} r={r} />} />
    </PanelSection>
  );
}

function LiftedFromRow({ r }: { r: MemoryFromRow }) {
  return (
    <li className="kb-panel__row">
      <Link className="kb-panel__name" to={`/memory?kb=${encodeURIComponent(r.kb)}`}>
        {r.title}
      </Link>
      {r.summary && (
        <span className="kb-panel__meta kb-pinsp__clamp" title={r.summary}>
          {r.summary}
        </span>
      )}
      <span className="kb-panel__meta">
        {[r.kb, r.author, r.anchor?.kind === "section" && `§${r.anchor.id}`].filter(Boolean).join(" · ")}
      </span>
    </li>
  );
}
