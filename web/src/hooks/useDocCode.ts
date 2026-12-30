import { useEffect, useRef } from "react";
import { useSearchParams } from "react-router-dom";
import { httpCodeUrl } from "../lib/siblingChip";
import { useCodeRefs } from "./useCodeRefs";
import { useDocLens, useDocLensScorecard, useSetDocLensPin } from "./useDocLens";
import { useKbs } from "./useKbs";

/// The code a document cites, as the reader's panel needs it: the citations kb
/// knows (same-origin), and what kb-code says about them (cross-origin, the
/// fourth #23 exception). `want` is false while nothing shows any of it.
///
/// It lives in the panel's shell and not in the Links tab, because the drift
/// mark on that tab must show while About is open.
export function useDocCode(kb: string, docId: string, want: boolean) {
  const [searchParams, setSearchParams] = useSearchParams();
  const { data: kbs } = useKbs();
  // `code_url` is what the operator typed into kb.toml. A value that is no
  // absolute address counts as none: `fetch` would take it relative to this
  // very page.
  const codeUrl = httpCodeUrl(kbs?.find((k) => k.name === kb)?.code_url);
  const refs = useCodeRefs(kb, docId, want);
  const hasRefs = (refs.data?.refs.length ?? 0) > 0;
  const repo = searchParams.get("repo");
  const setRepo = (next: string) =>
    setSearchParams(
      (prev) => {
        const params = new URLSearchParams(prev);
        params.set("repo", next);
        return params;
      },
      { replace: true },
    );
  const scorecard = useDocLensScorecard(codeUrl, kb, docId, hasRefs);
  const lens = useDocLens(codeUrl, kb, docId, hasRefs ? repo : null);

  // The checkout picked last for this document is chosen by itself, once per
  // document: later `?repo=` changes are the reader's own.
  const seededFor = useRef<string | null>(null);
  useEffect(() => {
    if (seededFor.current === docId || repo || !scorecard.data) return;
    seededFor.current = docId;
    if (scorecard.data.pinned_repo) setRepo(scorecard.data.pinned_repo);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [docId, scorecard.data, repo]);

  const setPin = useSetDocLensPin(codeUrl, kb, docId);
  return {
    codeUrl,
    refs,
    repo,
    scorecard,
    lens,
    /** Citations known to have moved. 0 also when nothing could be checked: no answer is no claim. */
    drifted: hasRefs && repo ? (lens.data?.counts.drifted ?? 0) : 0,
    /** A chosen checkout is in the address and remembered for this document. */
    pickRepo: (next: string) => {
      setRepo(next);
      setPin.mutate({ repo: next, docHash: refs.data?.doc_hash ?? null });
    },
  };
}

export type DocCode = ReturnType<typeof useDocCode>;
