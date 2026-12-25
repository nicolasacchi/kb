import type { Cluster } from "@kb/ui/ViewBar";
import type { SearchMode, SearchScope } from "../api/client";
import { SEARCH_SORTS, type SearchSort } from "./searchSort";

export const SEARCH_LIMITS = [20, 50, 100, 200] as const;

// `GET /api/kbs` carries each kb's `embedding_model` (null = none), so a
// single-kb search knows up front (`kbHasNoEmbeddingModel`). The daemon also
// refuses hybrid/semantic on a kb with no model with a 400 whose message names
// `embedding_model`; that refusal stays the fallback for the federated scope
// and for a kbs list that has not loaded yet.
export function isNoEmbeddingModelError(error: string | null | undefined): boolean {
  return !!error && /embedding_model/.test(error);
}

/// True only when the listing PROVES there is no model: the active kb for a
/// single-kb search, or every kb for the federated scope. An unknown kb or an
/// empty listing is "don't know" (false), leaving the reactive detection.
export function kbHasNoEmbeddingModel(
  kbs: ReadonlyArray<{ name: string; embedding_model?: string | null }>,
  scope: SearchScope,
  activeKb: string | undefined,
): boolean {
  if (scope === "all") return kbs.length > 0 && kbs.every((k) => k.embedding_model === null);
  const kb = kbs.find((k) => k.name === activeKb);
  return !!kb && kb.embedding_model === null;
}

export const NO_MODEL_REASON = "Only keyword search: this kb has no embedding model.";

/// The mode a search runs in. An address that names one gets it; without one it
/// is hybrid, unless the kb is known to have no model: there hybrid can only be
/// refused, so keyword is the default.
export function searchMode(asked: string | null, noModel: boolean): SearchMode {
  if (asked === "hybrid" || asked === "keyword" || asked === "semantic") return asked;
  return noModel ? "keyword" : "hybrid";
}

export type SearchControlsArgs = {
  mode: SearchMode;
  scope: SearchScope;
  limit: number;
  sort: SearchSort;
  /** True once the active kb has refused a model-backed mode. */
  noModel: boolean;
  onMode: (m: SearchMode) => void;
  onScope: (s: SearchScope) => void;
  onLimit: (n: number) => void;
  onSort: (s: SearchSort) => void;
  /** Phone only: the sort sheet has no inline direction toggle, so it gets one row for the axes where it reads
   *  (words, reading progress). Absent: the clusters are exactly what they were. */
  dirToggle?: { dir: "asc" | "desc"; onToggle: () => void };
};

// The search page's controls as ONE ViewBar: Mode, Scope, Results, Sort.
// When the kb has no embedding model, hybrid and semantic are disabled (keyword
// stays available); SearchViewBar names why once, under the bar and as a title.
export function buildSearchClusters(a: SearchControlsArgs): Cluster[] {
  return [
    {
      label: "Mode",
      controls: a.noModel
        ? [
            {
              id: "mode-keyword",
              label: "Mode",
              kind: "segment",
              value: a.mode,
              options: [{ value: "keyword", label: "keyword" }],
              onSelect: () => a.onMode("keyword"),
            },
            {
              id: "mode-model",
              label: "Model modes",
              kind: "segment",
              value: a.mode,
              disabled: true,
              options: [
                { value: "hybrid", label: "hybrid" },
                { value: "semantic", label: "semantic" },
              ],
            },
          ]
        : [
            {
              id: "mode",
              label: "Mode",
              kind: "segment",
              value: a.mode,
              options: [
                { value: "hybrid", label: "hybrid" },
                { value: "keyword", label: "keyword" },
                { value: "semantic", label: "semantic" },
              ],
              onSelect: (v) => v && a.onMode(v as SearchMode),
            },
          ],
    },
    {
      label: "Scope",
      controls: [
        {
          id: "scope",
          label: "Scope",
          kind: "segment",
          value: a.scope,
          options: [
            { value: "one", label: "this kb" },
            { value: "all", label: "all corpora" },
          ],
          onSelect: (v) => v && a.onScope(v as SearchScope),
        },
      ],
    },
    {
      label: "Results",
      controls: [
        {
          id: "limit",
          label: "Results",
          kind: "select",
          value: String(a.limit),
          options: SEARCH_LIMITS.map((n) => ({ value: String(n), label: String(n) })),
          onSelect: (v) => v && a.onLimit(Number(v)),
        },
      ],
    },
    {
      label: "Sort",
      controls: [
        {
          id: "sort",
          label: "Sort",
          kind: "select",
          value: a.sort,
          options: SEARCH_SORTS.map((o) => ({ value: o.key, label: o.label })),
          onSelect: (v) => v && a.onSort(v as SearchSort),
        },
        ...(a.dirToggle && (a.sort === "words" || a.sort === "progress")
          ? [
              {
                id: "sort-dir",
                label: a.dirToggle.dir === "desc" ? "descending" : "ascending",
                kind: "button" as const,
                onSelect: () => a.dirToggle?.onToggle(),
              },
            ]
          : []),
      ],
    },
  ];
}
