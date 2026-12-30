import { useMemo } from "react";
import { useQuery } from "@tanstack/react-query";
import { Link } from "react-router-dom";
import {
  fetchDocsPage,
  fetchFacets,
  fetchTags,
  search,
  type DocSummary,
  type SearchMode,
} from "../../api/client";
import { artifactHref } from "../../lib/artifactHref";
import { wayLabel } from "../../lib/searchControls";
import { NO_SEARCH_FILTERS, type SearchFilters } from "../../lib/searchFilters";

const SEARCH_MODES: SearchMode[] = ["hybrid", "keyword", "semantic"];
const PROBE_LIMIT = 8;
const SAMPLE_DECK_SIZE = 6;

export type ZeroHitRecoveryProps = {
  q: string;
  mode: SearchMode;
  /// The corpus that was asked. Without one (a search in every corpus) there is
  /// nothing near to offer and nothing is asked: a wide search is too slow to try twice.
  kb: string | undefined;
  filters: SearchFilters;
  hasFilters: boolean;
  /// No embedding model: hybrid and semantic would only be refused, so they are
  /// neither tried nor offered.
  noModel?: boolean;
  set: (key: string, value: string | null) => void;
  setMany: (patch: Record<string, string | null>) => void;
};

type ProbeChipDef = {
  key: string;
  label: string;
  count?: number;
  loading: boolean;
  onClick: () => void;
};

// One small, cached try of the same words in the same corpus, another way or without the filters. Its key is under
// `["search", ...]` (queryClient.ts, which reads the corpus out of it), so a changed document makes it stale with the rest.
function useProbe(enabled: boolean, q: string, mode: SearchMode, kb: string | undefined, filters: SearchFilters | null) {
  return useQuery({
    queryKey: ["search", "probe", q, mode, "one", kb ?? null, filters] as const,
    enabled: enabled && kb !== undefined,
    queryFn: ({ signal }) => search(q, { ...(filters ?? {}), mode, scope: "one", kb, limit: PROBE_LIMIT, signal }),
    staleTime: Infinity,
  });
}

// What stands under "No matches": the same words asked another way, each with what it would find, then a few things
// to open. Never a dead end.
export default function ZeroHitRecovery({
  q,
  mode,
  kb,
  filters,
  hasFilters,
  noModel = false,
  set,
  setMany,
}: ZeroHitRecoveryProps) {
  const hasQuery = q.trim().length > 0;
  const otherModes = useMemo(
    () => SEARCH_MODES.filter((m) => m !== mode),
    [mode],
  );

  const tried = hasQuery && kb !== undefined;
  const modeAProbe = useProbe(tried && !(noModel && otherModes[0] !== "keyword"), q, otherModes[0], kb, filters);
  const modeBProbe = useProbe(tried && !(noModel && otherModes[1] !== "keyword"), q, otherModes[1], kb, filters);
  const noFiltersProbe = useProbe(tried && hasFilters, q, mode, kb, null);

  const chips: ProbeChipDef[] = [];
  if (tried) {
    for (const [other, probe] of [
      [otherModes[0], modeAProbe],
      [otherModes[1], modeBProbe],
    ] as const) {
      // A mode that cannot run here is no way out.
      if ((noModel && other !== "keyword") || probe.isError) continue;
      chips.push({
        key: `mode:${other}`,
        label: wayLabel(other),
        count: probe.data?.hits.length,
        loading: probe.isFetching,
        onClick: () => set("mode", other === "hybrid" ? null : other),
      });
    }
    if (hasFilters) {
      chips.push({
        key: "filters:clear",
        label: "Without the filters",
        count: noFiltersProbe.data?.hits.length,
        loading: noFiltersProbe.isFetching,
        onClick: () => setMany(NO_SEARCH_FILTERS),
      });
    }
  }

  const tagsQ = useQuery({
    queryKey: ["tags", kb],
    enabled: !!kb,
    queryFn: ({ signal }) => fetchTags(kb as string, signal),
    staleTime: Infinity,
  });
  const facetsQ = useQuery({
    queryKey: ["facets", kb],
    enabled: !!kb,
    queryFn: ({ signal }) => fetchFacets(kb as string, signal),
    staleTime: Infinity,
  });
  const sampleQ = useQuery({
    queryKey: ["docs", kb, "zero-hit-sample", SAMPLE_DECK_SIZE] as const,
    enabled: !!kb,
    queryFn: ({ signal }) =>
      fetchDocsPage(kb as string, {
        offset: 0,
        limit: SAMPLE_DECK_SIZE,
        sort: "recent",
        signal,
      }),
    staleTime: Infinity,
  });

  const topTags = useMemo(
    () => [...(tagsQ.data ?? [])].sort((a, b) => b.count - a.count).slice(0, 3),
    [tagsQ.data],
  );
  const topCategories = useMemo(
    () =>
      [...(facetsQ.data?.categories ?? [])]
        .sort((a, b) => b.count - a.count)
        .slice(0, 2),
    [facetsQ.data],
  );
  const sampleDocs: DocSummary[] = sampleQ.data?.docs ?? [];
  const hasExamples = topTags.length > 0 || topCategories.length > 0;
  const hasMuseum = hasExamples || sampleDocs.length > 0;

  if (chips.length === 0 && !hasMuseum) return null;

  return (
    <div className="kb-zero">
      {chips.length > 0 && (
        <div
          className="kb-zero__probes"
          role="group"
          aria-label="Search another way"
        >
          {chips.map((c) => {
            const pending = c.loading && c.count == null;
            const noHits = c.count === 0;
            return (
              <button
                key={c.key}
                type="button"
                className="kb-zero__probe"
                disabled={pending || noHits}
                onClick={c.onClick}
              >
                <span className="kb-zero__probe-label">{c.label}</span>
                {pending ? (
                  <span className="kb-zero__probe-skel" aria-hidden="true" />
                ) : c.count != null ? (
                  <span className="kb-zero__probe-n">
                    {c.count}
                    {c.count === PROBE_LIMIT ? "+" : ""}
                  </span>
                ) : null}
              </button>
            );
          })}
        </div>
      )}

      {hasMuseum && kb && (
        <div className="kb-zero__museum">
          <h2 className="kb-zero__museum-h">Or look at these</h2>
          {hasExamples && (
            <div className="kb-zero__examples">
              {topTags.map((t) => (
                <button
                  key={`tag:${t.name}`}
                  type="button"
                  className="kb-zero__example"
                  onClick={() => setMany({ q: null, tags: t.name, category: null })}
                >
                  Tag: {t.name}
                </button>
              ))}
              {topCategories.map((c) => (
                <button
                  key={`cat:${c.value}`}
                  type="button"
                  className="kb-zero__example"
                  onClick={() => setMany({ q: null, category: c.value, tags: null })}
                >
                  {c.value}
                </button>
              ))}
            </div>
          )}
          {sampleDocs.length > 0 && (
            <div className="kb-zero__deck">
              {sampleDocs.map((d) => (
                <Link
                  key={d.id}
                  to={artifactHref(kb, d.source_relative)}
                  className="kb-zero__deck-card"
                  title={d.title || undefined}
                >
                  {d.title || "(untitled)"}
                </Link>
              ))}
            </div>
          )}
        </div>
      )}
    </div>
  );
}
