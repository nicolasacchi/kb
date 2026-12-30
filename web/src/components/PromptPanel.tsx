import { useState } from "react";
import { useQuery } from "@tanstack/react-query";
import { fetchPrompt, lookupArtifact } from "../api/client";
import { LoadingRows } from "@kb/ui/LoadingRows";
import { diffLines, type PromptDiffLine } from "../lib/promptDiff";
import { toast } from "../lib/toast";

// The request a document was made from (its `<template id="kb-prompt">`). The
// Sessions tab mounts it only while its part, "The first request", is open.
//
// Query key `["prompt", kb, id]`, staleTime Infinity, no bridge wiring: it only
// changes on reindex (queryClient.ts has the reasons).
//
// `stripped: true` (the corpus keeps it from a reader who is not on this
// machine) is said in a sentence: it is no error.

// Mirrors `kb_core::parser::PROMPT_MAX_BYTES` — display-only (the daemon
// already applied this cap at index time; this is just so the byte count
// reads in context rather than as a bare, unexplained number).
const PROMPT_CAP_BYTES = 8 * 1024;

// A 12-hex canonical artifact id (`kb_core::ids::ArtifactId`'s shape) vs.
// anything else, which is treated as a source-relative path / filename and
// resolved via the same `/lookup` endpoint `kb versions`/`kb diff` use.
const HEX_ID_RE = /^[0-9a-f]{12}$/i;

export default function PromptPanel({
  kb,
  artifactId,
}: {
  kb: string;
  artifactId: string;
}) {
  const [compareOpen, setCompareOpen] = useState(false);
  const [compareQuery, setCompareQuery] = useState("");
  const [compareTargetId, setCompareTargetId] = useState<string | null>(null);
  const [resolving, setResolving] = useState(false);
  const [resolveError, setResolveError] = useState<string | null>(null);

  const { data, isError, refetch } = useQuery({
    queryKey: ["prompt", kb, artifactId],
    queryFn: ({ signal }) => fetchPrompt(kb, artifactId, signal),
    staleTime: Infinity,
  });

  // Sentinel key when nothing is picked yet — `enabled: false` means it's
  // never actually fetched, but the queryKey shape stays stable across
  // renders (React Query wants a consistent key per hook call site).
  const cmp = useQuery({
    queryKey: ["prompt", kb, compareTargetId ?? "__kb-promptpanel-none__"],
    queryFn: ({ signal }) => fetchPrompt(kb, compareTargetId as string, signal),
    enabled: compareTargetId != null,
    staleTime: Infinity,
  });

  if (isError) {
    return (
      <div className="kb-panel__tools" role="alert">
        <span className="kb-panel__err">The request could not be loaded.</span>
        <button type="button" className="kb-panel__btn" onClick={() => void refetch()}>
          Try again
        </button>
      </div>
    );
  }
  if (!data) return <LoadingRows rows={3} rowHeight="20px" label="Loading the request" />;
  if (data.stripped) {
    return <p className="kb-panel__hint">It is only shown on the machine kb runs on.</p>;
  }
  if (!data.prompt) return <p className="kb-panel__hint">This document does not carry one.</p>;

  const promptText = data.prompt;

  async function onCompareSubmit() {
    const q = compareQuery.trim();
    if (!q) return;
    setResolveError(null);
    if (HEX_ID_RE.test(q)) {
      setCompareTargetId(q);
      return;
    }
    setResolving(true);
    try {
      const hit = await lookupArtifact(kb, q);
      if (hit.kind === "exact" || hit.kind === "unique_suffix") {
        setCompareTargetId(hit.id);
      } else if (hit.kind === "not_found") {
        setResolveError(`no artifact matches "${q}"`);
      } else {
        setResolveError(
          `"${q}" is ambiguous (${hit.candidates.length} matches) — try a fuller path`,
        );
      }
    } catch (e) {
      setResolveError(e instanceof Error ? e.message : String(e));
    } finally {
      setResolving(false);
    }
  }

  function onCopyAsTemplate() {
    const bundle = `<template id="kb-prompt">${promptText}</template>`;
    navigator.clipboard
      ?.writeText(bundle)
      .then(() => toast.ok('prompt copied as a <template id="kb-prompt"> block'))
      .catch(() => toast.err("couldn't copy prompt"));
  }

  const diff: PromptDiffLine[] | null =
    compareTargetId != null && cmp.data?.prompt != null
      ? diffLines(cmp.data.prompt, promptText)
      : null;

  return (
    <div className="kb-promptpanel">
      <p className="kb-panel__meta">
        {data.size_bytes} of {PROMPT_CAP_BYTES} bytes
      </p>
      <pre className="kb-promptpanel__text">{promptText}</pre>
      <div className="kb-panel__tools">
        <button type="button" className="kb-panel__btn" data-kb-act="prompt-copy-template" onClick={onCopyAsTemplate}>
          Copy as template
        </button>
        <button
          type="button"
          className="kb-panel__btn"
          data-kb-act="prompt-compare"
          aria-expanded={compareOpen}
          onClick={() => setCompareOpen((v) => !v)}
        >
          Compare
        </button>
      </div>
      {compareOpen && (
        <div className="kb-promptpanel__compare">
          <div className="kb-panel__tools">
            <input
              type="text"
              className="kb-panel__field"
              placeholder="id or path of another document"
              value={compareQuery}
              onChange={(e) => setCompareQuery(e.target.value)}
              onKeyDown={(e) => {
                if (e.key === "Enter") void onCompareSubmit();
              }}
            />
            <button
              type="button"
              className="kb-panel__btn"
              data-kb-act="prompt-compare-go"
              disabled={resolving || !compareQuery.trim()}
              onClick={() => void onCompareSubmit()}
            >
              Compare
            </button>
          </div>
          {resolving && <div className="kb-panel__hint">resolving…</div>}
          {resolveError && (
            <div className="kb-panel__err">{resolveError}</div>
          )}
          {compareTargetId && cmp.isLoading && (
            <div className="kb-panel__hint">fetching…</div>
          )}
          {compareTargetId && !cmp.isLoading && cmp.data?.stripped && (
            <div className="kb-panel__err">
              {compareTargetId}'s prompt is withheld on this corpus for
              non-local readers
            </div>
          )}
          {compareTargetId &&
            !cmp.isLoading &&
            cmp.data &&
            !cmp.data.stripped &&
            !cmp.data.prompt && (
              <div className="kb-panel__hint">
                {compareTargetId} has no stored prompt
              </div>
            )}
          {diff && (
            <div className="kb-promptpanel__diff">
              {diff.map((ln, i) => (
                <div
                  key={i}
                  className={`kb-promptpanel__diffline kb-promptpanel__diffline--${ln.tag}`}
                >
                  <span className="kb-promptpanel__diffsign" aria-hidden>
                    {ln.tag === "insert"
                      ? "+"
                      : ln.tag === "delete"
                        ? "-"
                        : " "}
                  </span>
                  <span className="kb-promptpanel__difftext">
                    {ln.text}
                  </span>
                </div>
              ))}
            </div>
          )}
        </div>
      )}
    </div>
  );
}
