import type { SearchMode, SearchScope } from "../api/client";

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

export const NO_MODEL_REASON = "Only the exact words: this corpus has no model for the meaning.";

/// The mode a search runs in. An address that names one gets it; without one it
/// is hybrid, unless the kb is known to have no model: there hybrid can only be
/// refused, so keyword is the default.
export function searchMode(asked: string | null, noModel: boolean): SearchMode {
  if (asked === "hybrid" || asked === "keyword" || asked === "semantic") return asked;
  return noModel ? "keyword" : "hybrid";
}

/// The ways of searching in words a person can choose between, the usual one first.
export const SEARCH_WAYS: readonly { value: SearchMode; label: string }[] = [
  { value: "hybrid", label: "Words and meaning" },
  { value: "keyword", label: "Exact words only" },
  { value: "semantic", label: "Meaning only" },
];

export const wayLabel = (mode: SearchMode): string => SEARCH_WAYS.find((w) => w.value === mode)?.label ?? mode;
