import { useEffect, useMemo, useState } from "react";
import { useQuery } from "@tanstack/react-query";
import {
  fetchHierarchyCallees,
  fetchHierarchyCallers,
  fetchHierarchyTypes,
} from "../../api/client";
import type { LensDeclaration, Symbol } from "../../api/types";
import { canListCalls, lineTextAt, nameColumn } from "../../lib/entityPosition";
import { isTypeIshKind } from "../../lib/hierarchyState";
import { symbolAtLine } from "../../lib/outline";
import HistorySignals from "./HistorySignals";

function sessionDiffHref(sessionId: string): string {
  return `/session/${encodeURIComponent(sessionId)}/diff`;
}

export interface EntityRailProps {
  repo: string;
  path: string;
  /** 1-based cursor line (live). */
  cursorLine: number | null;
  symbols: Symbol[];
  /** The open file's language, as the server names it. */
  lang?: string | null;
  /** The open file's text: finds the column a symbol's name stands at. */
  content?: string;
  /** Optional lenses for the open file (usage counts without a second fetch). */
  lenses?: LensDeclaration[] | null;
  onOpenGraph?: (pos: { line: number; col: number; word: string }) => void;
  onJump?: (line: number) => void;
  onOpenImpact?: (pos: { line: number; col: number; word: string }) => void;
}

function lensFor(lenses: LensDeclaration[] | null | undefined, sym: Symbol | null): LensDeclaration | null {
  if (!lenses || !sym) return null;
  return lenses.find((d) => d.line === sym.line_start && d.name === sym.name) ?? null;
}

function docExcerpt(doc: string | null | undefined, max = 280): string | null {
  if (!doc) return null;
  const t = doc.trim();
  if (t.length <= max) return t;
  return t.slice(0, max - 1) + "…";
}

/**
 * Entity inspector tab body (V3.1-H3b): the passport of the symbol around the
 * cursor, read from the file's own symbols.
 * Hierarchy counts are lazy — fetched only while `visible`.
 * V3.2-B3 adds History signals for the CURRENT FILE (also lazy on tab).
 */
export default function EntityRail({
  repo,
  path,
  cursorLine,
  symbols,
  lang = null,
  content,
  lenses,
  onOpenGraph,
  onJump,
  onOpenImpact,
}: EntityRailProps) {
  // V70-A4 — MOUNTING is the gate. `InspectorRail` renders this body only
  // under the tabs that contain it (All and Understand), so being mounted
  // already means "the operator is looking at me"; the previous
  // `useInspectorTab("reader")` read here was the fragile second consumer
  // the layout recon flagged (docs/research/kb-code-v7-evidence/recon/
  // layout-rails-panels.md §6.7: read-once-on-mount, "correct today only
  // because EntityRail is conditionally rendered BY the tab check"). With
  // the Desk owning the rail tab, that read could go stale; deleting it
  // removes the second home for one piece of state rather than syncing it.
  const visible = true;

  const [debouncedLine, setDebouncedLine] = useState(cursorLine);

  useEffect(() => {
    const t = window.setTimeout(() => setDebouncedLine(cursorLine), 250);
    return () => window.clearTimeout(t);
  }, [cursorLine]);

  const covering = useMemo(
    () => (debouncedLine == null ? null : symbolAtLine(symbols, debouncedLine)),
    [symbols, debouncedLine],
  );

  const ident = covering?.name ?? null;
  const kind = covering?.kind ?? null;
  const signature = covering?.signature ?? null;
  const container = covering?.container ?? null;
  const doc = docExcerpt(covering?.doc ?? null);
  const lens = lensFor(lenses, covering);

  // Graph, impact and calls are asked about a place in the file, and that
  // place has to be the name itself.
  const defLine = covering?.line_start ?? 1;
  const defCol = useMemo(
    () =>
      covering
        ? nameColumn(lineTextAt(content ?? "", covering.line_start), covering.name, covering.col_start)
        : 0,
    [covering, content],
  );
  const isType = isTypeIshKind(kind);
  const hasCalls = canListCalls(lang, kind);

  const callersQ = useQuery({
    queryKey: ["entity-callers", repo, path, defLine, defCol],
    queryFn: () => fetchHierarchyCallers({ repo, path, line: defLine, col: defCol }),
    enabled: visible && hasCalls && !!repo,
    staleTime: 60_000,
  });
  const calleesQ = useQuery({
    queryKey: ["entity-callees", repo, path, defLine, defCol],
    queryFn: () => fetchHierarchyCallees({ repo, path, line: defLine, col: defCol }),
    enabled: visible && hasCalls && !!repo,
    staleTime: 60_000,
  });
  const typesQ = useQuery({
    queryKey: ["entity-types", repo, ident, path],
    queryFn: () => fetchHierarchyTypes(repo, ident as string, path),
    enabled: visible && !!ident && isType && !!repo,
    staleTime: 60_000,
  });

  const usageExact = lens?.usages.exact;
  const usageLikely = lens?.usages.likely;
  const usageCand = lens?.usages.candidate;
  const usageTotal =
    usageExact != null
      ? (usageExact ?? 0) + (usageLikely ?? 0) + (usageCand ?? 0)
      : null;

  const callerCount = callersQ.data?.callers?.length ?? null;
  const calleeCount = calleesQ.data?.callees?.length ?? null;
  const implCount =
    lens?.implementors ??
    (typesQ.data ? typesQ.data.subtypes.length : null);

  const sessionId = lens?.session?.id ?? null;
  const authorKind = lens?.author?.kind ?? null;
  const authorLabel = lens?.author?.label ?? null;

  return (
    <div className="kbc-entity" data-kbc-entity>
      {!covering ? (
        <div className="kbc-inspector__hint" data-kbc-entity-empty>
          {symbols.length === 0
            ? "No symbols in this file."
            : "Put the cursor in a symbol to see its signature, usages and calls."}
        </div>
      ) : (
        <>
          <div className="kbc-entity__head">
            <span className="kbc-entity__name" data-kbc-entity-name>
              {ident ?? "…"}
            </span>
            {kind && (
              <span className="kbc-entity__kind" data-kbc-entity-kind>
                {kind}
              </span>
            )}
          </div>

          {signature && (
            <code className="kbc-entity__sig" data-kbc-entity-sig>
              {signature}
            </code>
          )}

          {container && (
            <div className="kbc-entity__row">
              <span className="kbc-entity__lab">in</span> {container}
            </div>
          )}

          {doc && (
            <pre className="kbc-entity__doc" data-kbc-entity-doc>
              {doc}
            </pre>
          )}

          <div className="kbc-entity__counts" data-kbc-entity-counts>
            {usageTotal != null && (
              <span title={`exact ${usageExact} · likely ${usageLikely} · candidate ${usageCand}`}>
                {usageTotal} usages
              </span>
            )}
            {implCount != null && <span>{implCount} impls</span>}
            {callerCount != null && <span>{callerCount} callers</span>}
            {calleeCount != null && <span>{calleeCount} callees</span>}
            {(callersQ.isFetching || calleesQ.isFetching || typesQ.isFetching) && (
              <span className="kbc-entity__muted">…</span>
            )}
          </div>

          {(authorKind || sessionId) && (
            <div className="kbc-entity__row" data-kbc-entity-author>
              <span className="kbc-entity__lab">author</span>{" "}
              {authorKind ?? "—"}
              {authorLabel ? ` · ${authorLabel}` : ""}
              {sessionId && (
                <>
                  {" · "}
                  <a href={sessionDiffHref(sessionId)} data-kbc-entity-session={sessionId}>
                    session {sessionId.slice(0, 8)}
                  </a>
                </>
              )}
            </div>
          )}

          <div className="kbc-entity__actions">
            {onOpenGraph && ident && (
              <button
                type="button"
                className="kbc-entity__btn"
                data-kbc-entity-graph
                onClick={() =>
                  onOpenGraph({
                    line: defLine,
                    col: defCol,
                    word: ident,
                  })
                }
              >
                graph
              </button>
            )}
            {onOpenImpact && ident && (
              <button
                type="button"
                className="kbc-entity__btn"
                data-kbc-entity-impact
                onClick={() =>
                  onOpenImpact({
                    line: defLine,
                    col: defCol,
                    word: ident,
                  })
                }
              >
                impact
              </button>
            )}
            {onJump && covering && (
              <button
                type="button"
                className="kbc-entity__btn"
                data-kbc-entity-jump
                onClick={() => onJump(covering.line_start)}
              >
                go to decl
              </button>
            )}
          </div>
        </>
      )}

      {!!path && (
        <HistorySignals repo={repo} path={path} visible={visible} />
      )}
    </div>
  );
}
