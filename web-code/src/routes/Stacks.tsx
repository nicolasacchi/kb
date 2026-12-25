import { useEffect, useState } from "react";
import { useNavigate, useParams, useSearchParams } from "react-router";
import type { StackLayer } from "../api/types";
import EmptyState from "../components/EmptyState";
import FileChangeRow from "../components/history/FileChangeRow";
import { Icon } from "../components/iconSet";
import LoadFailed from "../components/LoadFailed";
import PageHeader from "../components/PageHeader";
import { useStacks, useStacksLayerDiff } from "../hooks/useStacks";
import { shortSha } from "../lib/format";
import {
  layerDiffHeader,
  layerTags,
  stacksUrl,
} from "../lib/stacksFormat";
import "../styles/stacks.css";
import "../styles/history.css";
import { useListScrollRestoration } from "../hooks/useScrollRestoration";
import { LoadingRows } from "@kb/ui/LoadingRows";

/// V3.3-U1 — `/r/:repo/~stacks`: dependent-branch stacks + layer-diff.
export default function Stacks() {
  // V70-A6 — root CLAUDE.md #31, ported: this list scrolls the WINDOW, so
  // one offset keyed on the full URL is the whole story. Back onto it lands
  // where the reader left, not where the browser guessed.
  useListScrollRestoration();
  const { repo = "" } = useParams<{ repo: string }>();
  const [searchParams] = useSearchParams();
  const navigate = useNavigate();

  const all = searchParams.get("all") === "1" || searchParams.get("all") === "true";
  const branchParam = searchParams.get("branch") ?? "";

  const [selectedBranch, setSelectedBranch] = useState(branchParam);

  useEffect(() => {
    setSelectedBranch(branchParam);
  }, [branchParam]);

  // V76-R4d round 2 — react-router 7 wraps every navigation state update in
  // React.startTransition (no opt-out), so a controlled checkbox bound
  // DIRECTLY to a search param stays at the last committed render's value
  // until the transition lands: React's restoreControlledState snaps the
  // DOM node back right after the change event, and Playwright's check()
  // reads exactly that moment ("Clicking the checkbox did not change its
  // state"). The standard v7 answer is LOCAL OPTIMISTIC state: the box
  // flips on the same tick as the change, and reconciles with the URL when
  // the navigation commits (the effect below). The stacks QUERY keeps
  // reading the URL — the URL stays the source of truth for data; only the
  // checkbox's own checked rendering is optimistic.
  const [allOptimistic, setAllOptimistic] = useState(all);
  useEffect(() => {
    setAllOptimistic(all);
  }, [all]);

  const stacksQ = useStacks({ repo, all });
  const layerDiffQ = useStacksLayerDiff(repo, selectedBranch || undefined, !!selectedBranch);

  function setAll(next: boolean) {
    setAllOptimistic(next);
    navigate(stacksUrl(repo, { all: next, branch: selectedBranch || undefined }), {
      replace: true,
    });
  }

  function selectLayer(layer: StackLayer) {
    setSelectedBranch(layer.branch);
    navigate(stacksUrl(repo, { all, branch: layer.branch }), { replace: true });
  }

  const stacks = stacksQ.data?.stacks ?? [];
  const empty = stacksQ.isSuccess && stacks.length === 0;

  return (
    <main className="kbc-stacks" id="main" data-kbc-stacks>
      <PageHeader
        title={`Stacks — ${repo}`}
        lede={
          <span data-kbc-stacks-hint>
            Branches built on each other. Each layer shows only its own changes, not the whole chain.
          </span>
        }
      />

      <div className="kbc-stacks__filters">
        <label className="kbc-stacks__all-lab">
          <input
            type="checkbox"
            checked={allOptimistic}
            onChange={(e) => setAll(e.target.checked)}
            data-kbc-stacks-all
          />
          Show single-layer branches
        </label>
        {stacksQ.data?.default_branch && (
          <span className="kbc-stacks__default" data-kbc-stacks-default>
            default branch: {stacksQ.data.default_branch}
          </span>
        )}
      </div>

      {stacksQ.data?.truncated && (
        <div className="kbc-stacks__banner" role="status" data-kbc-stacks-trunc>
          This repo has more branches than this page reads, so a stack may be missing.
        </div>
      )}

      {stacksQ.isLoading && <LoadingRows rows={6} rowHeight="64px" label="Loading the stacks" />}
      {stacksQ.error && (
        <LoadFailed
          what="the stacks"
          error={stacksQ.error}
          onRetry={() => void stacksQ.refetch()}
          stale={stacksQ.data !== undefined}
        />
      )}

      {empty && (
        <EmptyState
          icon={<Icon.List />}
          title="No dependent-branch stacks detected"
          hint={
            all
              ? "This repo has no local branch besides the default one."
              : "“Show single-layer branches” also lists branches that sit right on the default branch."
          }
        />
      )}

      <div className="kbc-stacks__body">
        <div className="kbc-stacks__list" data-kbc-stacks-list>
          {stacks.map((stack, si) => (
            <article
              key={si}
              className="kbc-stacks__card"
              data-kbc-stacks-card
              data-kbc-stacks-card-i={si}
            >
              <h2 className="kbc-stacks__card-title">
                Stack · {stack.layers.length} layer{stack.layers.length === 1 ? "" : "s"}
              </h2>
              <ol className="kbc-stacks__layers">
                {stack.layers.map((layer) => {
                  const active = selectedBranch === layer.branch;
                  const tags = layerTags(layer);
                  return (
                    <li key={layer.branch}>
                      <button
                        type="button"
                        className={
                          "kbc-stacks__layer" + (active ? " kbc-stacks__layer--active" : "")
                        }
                        onClick={() => selectLayer(layer)}
                        aria-pressed={active}
                        data-kbc-stacks-layer={layer.branch}
                      >
                        <span className="kbc-stacks__layer-branch">{layer.branch}</span>
                        <span className="kbc-stacks__layer-base">
                          {layer.unresolved ? "base unknown" : `← ${layer.base || "?"}`}
                        </span>
                        <span
                          className="kbc-stacks__layer-ab"
                          title={`${layer.ahead} commits ahead of its base, ${layer.behind} behind`}
                          data-kbc-stacks-ahead
                        >
                          +{layer.ahead}/−{layer.behind}
                        </span>
                        {tags.map((t) => (
                          <span
                            key={t.kind}
                            className={`kbc-stacks__tag kbc-stacks__tag--${t.kind}`}
                            data-kbc-stacks-tag={t.kind}
                          >
                            {t.label}
                          </span>
                        ))}
                        <span className="kbc-stacks__layer-tip" data-kbc-stacks-tip>
                          {shortSha(layer.tip.sha)} · {layer.tip.subject}
                        </span>
                      </button>
                    </li>
                  );
                })}
              </ol>
            </article>
          ))}
        </div>

        {!selectedBranch && stacks.length > 0 && (
          <p className="kbc-stacks__muted">Pick a layer to see its own diff.</p>
        )}
        {selectedBranch && (
          <div className="kbc-stacks__diff" data-kbc-stacks-diff>
            {layerDiffQ.isLoading && <LoadingRows rows={6} rowHeight="32px" label="Loading the layer's diff" />}
            {layerDiffQ.error && (
              <LoadFailed
                what="this layer's diff"
                error={layerDiffQ.error}
                onRetry={() => void layerDiffQ.refetch()}
                stale={layerDiffQ.data !== undefined}
              />
            )}
            {layerDiffQ.data && (
              <>
                <header className="kbc-stacks__diff-head" data-kbc-stacks-diff-head>
                  <h2 className="kbc-stacks__sub">{layerDiffQ.data.branch}</h2>
                  <p className="kbc-stacks__diff-meta">
                    {layerDiffHeader(
                      layerDiffQ.data.base,
                      layerDiffQ.data.base_tip,
                      layerDiffQ.data.stale,
                    )}
                  </p>
                  {layerDiffQ.data.stale && (
                    <div className="kbc-stacks__banner" role="status" data-kbc-stacks-stale>
                      The base branch moved on since this layer was made.
                    </div>
                  )}
                  {layerDiffQ.data.truncated && (
                    <div className="kbc-stacks__banner" role="status">
                      Not every file is shown.
                    </div>
                  )}
                  {layerDiffQ.data.commits_truncated && (
                    <div className="kbc-stacks__banner" role="status">
                      Not every commit was read.
                    </div>
                  )}
                </header>
                <div className="kbc-stacks__files" data-kbc-stacks-files>
                  {layerDiffQ.data.files.length === 0 ? (
                    <p className="kbc-stacks__muted">This layer changes no files.</p>
                  ) : (
                    layerDiffQ.data.files.map((f) => (
                      <FileChangeRow
                        key={f.path}
                        repo={repo}
                        file={f}
                        from={layerDiffQ.data.base_tip}
                        to={layerDiffQ.data.tip}
                        browseRef={layerDiffQ.data.tip}
                      />
                    ))
                  )}
                </div>
              </>
            )}
          </div>
        )}
      </div>
    </main>
  );
}
