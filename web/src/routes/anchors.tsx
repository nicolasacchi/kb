import { useMemo } from "react";
import { Link, useSearchParams } from "react-router-dom";
import { useAnchors } from "../hooks/useAnchors";
import { useStaleAnchors, type StaleAnchor } from "../hooks/useStaleAnchors";
import { useDocumentTitle } from "../hooks/useDocumentTitle";
import { artifactHref } from "../lib/artifactHref";
import { relativeAge } from "../lib/time";
import type { CorkboardEntry } from "../api/client";
import { toast } from "../lib/toast";
import { Icon } from "@kb/ui/icons";
import { LoadingRows } from "@kb/ui/LoadingRows";
import { StateCard } from "@kb/ui/StateCard";

// v0.10 K3 — /anchors view. Replaces the dedicated /stale-anchors
// route (which now permanent-redirects here with ?filter=stale).
//
// Two tabs:
//   - All   → the corkboard (pinned artifacts the user wants to keep
//             handy, persisted via /api/anchors).
//   - Stale → the legacy stale-comment-anchors dashboard (sessions +
//             cold-load from .anchors-stale.json sidecars).
//
// Filter selection lives in `?filter=all|stale` so the link is shareable
// and the back button hops cleanly between tabs.
type Filter = "all" | "stale";

export default function AnchorsRoute() {
  const [params, setParams] = useSearchParams();
  const filter: Filter = params.get("filter") === "stale" ? "stale" : "all";
  useDocumentTitle(filter === "stale" ? "Stale anchors" : "Anchors");

  return (
    <div className="anchors-view">
      <header className="anchors-view__head">
        <h1 className="anchors-view__title">Anchors</h1>
        <div className="anchors-view__tabs" role="group" aria-label="anchor filter">
          <button
            type="button"
            aria-pressed={filter === "all"}
            className={filter === "all" ? "is-on" : ""}
            onClick={() => {
              const next = new URLSearchParams(params);
              next.delete("filter");
              setParams(next, { replace: true });
            }}
          >
            All
          </button>
          <button
            type="button"
            aria-pressed={filter === "stale"}
            className={filter === "stale" ? "is-on" : ""}
            onClick={() => {
              const next = new URLSearchParams(params);
              next.set("filter", "stale");
              setParams(next, { replace: true });
            }}
          >
            Stale
          </button>
        </div>
      </header>

      {filter === "all" ? <AllPanel /> : <StalePanel />}
    </div>
  );
}

// --- All panel — the corkboard ---------------------------------------------

function AllPanel() {
  const { anchors, loading, error, pin, unpin, refresh } = useAnchors();
  if (loading) return <LoadingRows rows={5} rowHeight="40px" label="Loading anchors" />;
  if (error)
    return (
      <StateCard
        kind="degraded"
        title="The anchors could not be loaded"
        reason={error}
        actions={[{ label: "Try again", onClick: refresh }]}
      />
    );
  if (anchors.length === 0) {
    return (
      <StateCard
        kind="empty"
        icon={<Icon.Anchor />}
        title="No anchored documents yet"
        reason="Open a document and choose Anchor in its menu: it stays here for a fast return."
      />
    );
  }
  const remove = (a: CorkboardEntry) => {
    void unpin(a.kb, a.artifact_id);
    toast.ok(`Unpinned \u201c${a.title ?? a.artifact_id}\u201d`, {
      label: "Undo",
      onClick: () => void pin(a.kb, a.artifact_id),
    });
  };
  return (
    <ul className="anchors-view__list">
      {anchors.map((a) => (
        <AnchorRow key={`${a.kb}:${a.artifact_id}`} entry={a} onUnpin={() => remove(a)} />
      ))}
    </ul>
  );
}

function AnchorRow({
  entry,
  onUnpin,
}: {
  entry: CorkboardEntry;
  onUnpin: () => void;
}) {
  const orphan = !entry.source_relative;
  const inner = (
    <>
      <span className="anchors-view__title-text">{entry.title ?? entry.artifact_id}</span>
      <span className="anchors-view__meta">
        {orphan && <span className="anchors-view__gone">no longer in the kb</span>}
        <span className="anchors-view__kb">{entry.kb}</span>
        {entry.folder !== undefined && entry.folder.length > 0 && (
          <span className="anchors-view__folder" title={entry.folder}>
            {entry.folder}
          </span>
        )}
        <span className="anchors-view__age" title="anchored since">
          {relativeAge(entry.created_at)}
        </span>
      </span>
    </>
  );
  return (
    <li className={`anchors-view__row ${orphan ? "is-orphan" : ""}`}>
      {orphan ? (
        // Artifact left lance — the SPA can't deep-link; show the row
        // as a tombstone, in words, so the user can clean it up.
        <span className="anchors-view__row-link">{inner}</span>
      ) : (
        <Link
          to={artifactHref(entry.kb, entry.source_relative!)}
          className="anchors-view__row-link"
        >
          {inner}
        </Link>
      )}
      <button
        type="button"
        className="anchors-view__row-x"
        onClick={(e) => {
          e.preventDefault();
          e.stopPropagation();
          onUnpin();
        }}
        title="unpin"
        aria-label={`unpin ${entry.title ?? entry.artifact_id}`}
      >
        <Icon.X />
      </button>
    </li>
  );
}

// --- Stale panel — legacy stale-comment-anchors dashboard ------------------

function StalePanel() {
  const { stale, loading, error, reload } = useStaleAnchors();
  const grouped = useMemo(() => groupByArtifact(stale), [stale]);
  if (stale.length === 0) {
    if (loading) return <LoadingRows rows={5} rowHeight="40px" label="Loading stale anchors" />;
    if (error)
      return (
        <StateCard
          kind="degraded"
          title="The stale anchors could not be loaded"
          reason={error}
          actions={[{ label: "Try again", onClick: reload }]}
        />
      );
    return (
      <StateCard
        kind="empty"
        icon={<Icon.Anchor />}
        title="No stale anchors"
        reason="Every comment still finds the text it was written on. When a document changes and a comment loses its place, it shows up here."
      />
    );
  }
  return (
    <div className="anchors-view__stale">
      <p className="anchors-view__stale-count">
        {stale.length} comment{stale.length === 1 ? " has" : "s have"} lost {stale.length === 1 ? "its" : "their"} place
        in {grouped.length} document{grouped.length === 1 ? "" : "s"}. Open one to see its comments.
      </p>
      <ol className="anchors-view__stale-list">
        {grouped.map(({ kb, artifactId, sourceRelative, anchors }) => {
          const inner = (
            <>
              <span className="anchors-view__title-text">{sourceRelative ?? artifactId}</span>
              <span className="anchors-view__meta">
                <span className="anchors-view__kb">{kb}</span>
                <span className="anchors-view__badge anchors-view__badge--warn">
                  {anchors.length} stale
                </span>
              </span>
            </>
          );
          return (
            <li key={`${kb}:${artifactId}`} className="anchors-view__row">
              {sourceRelative ? (
                <Link
                  to={artifactHref(kb, sourceRelative, { panel: "comments" })}
                  className="anchors-view__row-link"
                >
                  {inner}
                </Link>
              ) : (
                <span className="anchors-view__row-link is-orphan">{inner}</span>
              )}
            </li>
          );
        })}
      </ol>
    </div>
  );
}

type StaleGroup = {
  kb: string;
  artifactId: string;
  sourceRelative?: string;
  anchors: StaleAnchor[];
};

function groupByArtifact(stale: StaleAnchor[]): StaleGroup[] {
  const map = new Map<string, StaleGroup>();
  for (const a of stale) {
    const key = `${a.kb}:${a.artifactId}`;
    const cur = map.get(key);
    if (cur) {
      cur.anchors.push(a);
      if (!cur.sourceRelative && a.sourceRelative)
        cur.sourceRelative = a.sourceRelative;
    } else
      map.set(key, {
        kb: a.kb,
        artifactId: a.artifactId,
        sourceRelative: a.sourceRelative,
        anchors: [a],
      });
  }
  return Array.from(map.values());
}
