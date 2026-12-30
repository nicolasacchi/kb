// What a session researched: its searches in kb and on the web, its skills, its
// subagents, its plans. The words are those of the capture. Nothing without one.
import type { ReactElement } from "react";
import type { ResearchItem } from "../../api/sessions";

const RESEARCH_LABELS: Record<string, string> = {
  kb_search: "kb",
  web: "web",
  skill: "skill",
  subagent: "subagent",
  plan_span: "plan",
  artifact_open: "open",
};

export function ResearchSection({ items, total }: { items: readonly ResearchItem[]; total: number }): ReactElement | null {
  if (items.length === 0) return null;
  return (
    <>
      <ul className="kb-ses__ins-list kb-ses__research" data-testid="session-research">
        {items.map((r, i) => (
          <li key={i} className={`kb-ses__research-row kb-ses__research-row--${r.kind}`}>
            <span className="kb-ses__research-kind">{RESEARCH_LABELS[r.kind] ?? r.kind}</span>
            <span className="kb-ses__research-q" title={r.query}>
              {r.query}
            </span>
          </li>
        ))}
      </ul>
      {total > items.length && (
        <p className="kb-sp__caption">
          showing {items.length} of {total}
        </p>
      )}
    </>
  );
}
