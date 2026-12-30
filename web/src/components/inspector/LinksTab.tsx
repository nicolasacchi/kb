import { useMemo } from "react";
import { useQuery } from "@tanstack/react-query";
import { Link } from "react-router-dom";
import { LoadingRows } from "@kb/ui/LoadingRows";
import { PanelRows, PanelSection } from "@kb/ui/SidePanel";
import { docIdQueryKey, fetchDocByIdLadder } from "../../api/artifactLookup";
import type { DocSummary } from "../../api/client";
import type { DocCode } from "../../hooks/useDocCode";
import { useEdges } from "../../hooks/useEdges";
import { artifactHref } from "../../lib/artifactHref";
import { tagColor, tagsFor } from "../../lib/derive";
import CodeRefsSection from "../CodeRefsSection";
import LiftedFromPanel from "../LiftedFromPanel";
import RelatedMemoriesPanel from "../RelatedMemoriesPanel";

/** Rows brought by one press on "Show more": each asks for its own title. */
const STEP = 20;

export default function LinksTab({ kb, doc, code }: { kb: string; doc: DocSummary; code: DocCode }) {
  const { edges, loading, failed, retry } = useEdges(kb);
  const { out, back } = useMemo(() => {
    const to = new Set<string>();
    const from = new Set<string>();
    for (const e of edges) {
      if (e.src === doc.id && e.dst !== doc.id) to.add(e.dst);
      if (e.dst === doc.id && e.src !== doc.id) from.add(e.src);
    }
    return { out: [...to], back: [...from] };
  }, [edges, doc.id]);

  const refs = code.refs.data;
  const showCode = refs !== undefined && (refs.never_scanned || refs.refs.length > 0);
  const codeFailed = refs === undefined && code.refs.isError;
  const waiting = loading || (refs === undefined && !codeFailed);
  // What the memories are looked up by: words about this document.
  const about = [doc.title, doc.summary].filter(Boolean).join(". ").slice(0, 240);
  return (
    <>
      {waiting && <LoadingRows rows={2} rowHeight="32px" label="Loading the links" />}
      {failed && <Failed what="The links" onRetry={retry} />}
      {out.length > 0 && <Linked kb={kb} title="This document links to" ids={out} what="links" />}
      {back.length > 0 && <Linked kb={kb} title="Documents that link here" ids={back} what="documents" />}
      {codeFailed && <Failed what="The code citations" onRetry={() => void code.refs.refetch()} />}
      {showCode && (
        <CodeRefsSection
          kb={kb}
          docId={doc.id}
          docPath={doc.source_relative}
          refCount={refs.ref_count ?? refs.refs.length}
          extractedAt={refs.extracted_at ?? null}
          codeRefsTruncated={refs.truncated === true}
          neverScanned={refs.never_scanned === true}
          codeUrl={code.codeUrl}
          repoParam={code.repo}
          onPickRepo={code.pickRepo}
          scorecardQuery={code.scorecard}
          docLensQuery={code.lens}
        />
      )}
      {!waiting && !failed && !codeFailed && !showCode && out.length + back.length === 0 && (
        <p className="kb-panel__hint">This document has no links yet.</p>
      )}
      <LiftedFromPanel kb={kb} artifactId={doc.id} />
      <RelatedMemoriesPanel kb={kb} query={about} />
    </>
  );
}

function Failed({ what, onRetry }: { what: string; onRetry: () => void }) {
  return (
    <div className="kb-panel__tools" role="alert">
      <span className="kb-panel__err">{what} could not be loaded.</span>
      <button type="button" className="kb-panel__btn" onClick={onRetry}>
        Try again
      </button>
    </div>
  );
}

function Linked({ kb, title, ids, what }: { kb: string; title: string; ids: string[]; what: string }) {
  return (
    <PanelSection title={title} note={ids.length}>
      <PanelRows items={ids} step={STEP} what={what} row={(id) => <LinkedDoc key={id} kb={kb} id={id} />} />
    </PanelSection>
  );
}

/// One linked document. It asks for its own title, in this corpus only (an edge
/// never leaves it, #29), and shares the answer with the link preview.
function LinkedDoc({ kb, id }: { kb: string; id: string }) {
  const { data, isError } = useQuery({
    queryKey: docIdQueryKey(kb, id),
    queryFn: ({ signal }) => fetchDocByIdLadder([kb], id, signal),
    retry: false,
  });
  const tag = data && tagsFor(data.doc)[0];
  return (
    <li className="kb-panel__row kb-pinsp__nbr">
      <span className="kb-pinsp__nbr-dot" style={{ background: tag ? tagColor(tag) : "var(--accent)" }} aria-hidden="true" />
      {data ? (
        <Link className="kb-panel__name" to={artifactHref(kb, data.doc.source_relative)}>
          {data.doc.title}
        </Link>
      ) : (
        // The id is all there is to show when the document could not be asked for.
        <code className="kb-panel__name">{isError ? id : "…"}</code>
      )}
    </li>
  );
}
