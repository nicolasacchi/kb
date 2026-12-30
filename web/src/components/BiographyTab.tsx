import { useMemo, useState } from "react";
import { Link } from "react-router-dom";
import { LoadingRows } from "@kb/ui/LoadingRows";
import type { DocSummary } from "../api/client";
import {
  assembleBiography,
  splitBiography,
  type BioEvent,
} from "../lib/biography";
import { sessionColorFor } from "../lib/sessionColor";
import { relativeAge } from "../lib/time";
import { sessionTurnUrl } from "../lib/sessionsUrl";
import { toast } from "../lib/toast";
import { useArtifactSessions } from "../hooks/useSessions";
import { useReview } from "../hooks/useReview";
import { useVersions } from "../hooks/useVersions";

// Everything that happened to the document, newest first: the session it came
// from, every session that touched it later (with its decisions and commits),
// its comments and its versions. Every row leads to a page or tab there is
// already (invariant #30); nothing here has an endpoint of its own. The Sessions
// tab mounts it only while its part is open.
export default function BiographyTab({
  kb,
  doc,
  onComments,
  onVersions,
}: {
  kb: string;
  doc: DocSummary;
  onComments?: () => void;
  onVersions?: () => void;
}) {
  const { sessions, loading: sessionsLoading } = useArtifactSessions(
    kb,
    doc.id,
  );
  // Shares the SAME ["review", kb, artifactId] cache entry Detail's own
  // useReview call already warmed — no extra network round-trip.
  const review = useReview(kb, doc.id);
  const { versions, loading: versionsLoading } = useVersions(kb, doc.id, true);

  const events = useMemo(
    () =>
      assembleBiography({
        sessions,
        comments: review.file?.comments ?? [],
        versions,
      }),
    [sessions, review.file, versions],
  );

  const [expanded, setExpanded] = useState(false);
  const { visible, collapsed } = splitBiography(events);
  const shown = expanded ? events : visible;
  const loading = sessionsLoading || review.loading || versionsLoading;

  if (events.length === 0) {
    return loading ? (
      <LoadingRows rows={4} rowHeight="48px" label="Loading what happened" />
    ) : (
      <p className="kb-panel__hint">Nothing is known of this document's past yet.</p>
    );
  }

  return (
    <>
      <ol className="kb-bio">
        {shown.map((e) => (
          <BioRow
            key={e.id}
            event={e}
            onComments={onComments}
            onVersions={onVersions}
          />
        ))}
      </ol>
      {!expanded && collapsed.length > 0 && (
        <button
          type="button"
          className="kb-panel__btn kb-panel__btn--quiet"
          data-kb-act="story-expand"
          onClick={() => setExpanded(true)}
        >
          {collapsed.length} earlier event{collapsed.length === 1 ? "" : "s"}
        </button>
      )}
    </>
  );
}

// dot + rail line; content varies by kind below. Only session-rooted kinds
// (origin/session/decision/commit) get a colored dot (the shared session's
// color) — comments/version beats stay a neutral muted dot, per the calm-
// computing brief ("no colors beyond the session-color dot for session
// rows").
function BioRow({
  event,
  onComments,
  onVersions,
}: {
  event: BioEvent;
  onComments?: () => void;
  onVersions?: () => void;
}) {
  const dotColor =
    event.kind === "origin" ||
    event.kind === "session" ||
    event.kind === "decision" ||
    event.kind === "commit"
      ? sessionColorFor(event.sessionId)
      : undefined;
  return (
    <li className={`kb-bio__row kb-bio__row--${event.kind}`}>
      <span className="kb-bio__spine" aria-hidden>
        <span
          className="kb-bio__dot"
          style={dotColor ? { background: dotColor } : undefined}
        />
      </span>
      <div className="kb-bio__body">
        <BioRowContent
          event={event}
          onComments={onComments}
          onVersions={onVersions}
        />
      </div>
    </li>
  );
}

function BioRowContent({
  event,
  onComments,
  onVersions,
}: {
  event: BioEvent;
  onComments?: () => void;
  onVersions?: () => void;
}) {
  switch (event.kind) {
    case "origin":
    case "session": {
      const url = sessionTurnUrl(event.sessionId, null);
      const label = event.kind === "origin" ? "Origin" : "Session";
      return (
        <>
          <Link
            to={url}
            className="kb-bio__head"
            title={`${event.kb} · ${relativeAge(event.unix)}`}
          >
            <span
              className={`kb-bio__kindlbl kb-bio__kindlbl--${event.kind}`}
            >
              {label}
            </span>
            <span className="kb-bio__title">{event.displayName}</span>
          </Link>
          <div className="kb-bio__row2">
            <span>
              {[event.wrote && "Wrote", event.edited && "Edited", event.read && "Read"].filter(Boolean).join(", ")}
            </span>
            {/* W3.R-c — jump straight from the artifact's biography into the
                replay of the session that touched it. */}
            <Link
              className="kb-bio__replay"
              to={`/replay/${encodeURIComponent(event.kb)}/${encodeURIComponent(event.sessionId)}`}
              title="Replay this session beat by beat"
            >
              replay
            </Link>
            <span className="kb-bio__ago">{relativeAge(event.unix)}</span>
          </div>
          {event.firstUserPrompt && (
            <p className="kb-bio__excerpt">{event.firstUserPrompt}</p>
          )}
        </>
      );
    }
    case "decision": {
      const url = sessionTurnUrl(event.sessionId, null);
      return (
        <>
          <Link
            to={url}
            className="kb-bio__head"
            title={`${event.kb} · ${relativeAge(event.unix)}`}
          >
            <span className="kb-bio__kindlbl kb-bio__kindlbl--decision">
              {event.decisionKind === "plan" ? "Plan" : "Decision"}
            </span>
            <span className="kb-bio__ago">{relativeAge(event.unix)}</span>
          </Link>
          <p className="kb-bio__excerpt">{event.prompt}</p>
          {event.answer && <p className="kb-bio__answer">→ {event.answer}</p>}
        </>
      );
    }
    case "commit": {
      const url = sessionTurnUrl(event.sessionId, null);
      return (
        <>
          <div className="kb-bio__head">
            <Link
              to={url}
              className="kb-bio__kindlbl kb-bio__kindlbl--commit"
              title={`${event.kb} · ${relativeAge(event.unix)}`}
            >
              Commit
            </Link>
            <CopyShaChip sha={event.sha} />
            {/* "Detected, not ground truth" — borrowed from kb-code's
                Attribution ladder (look only); an unresolved sha never
                gets a fabricated label beyond its own prefix. */}
            <span
              className={`kb-bio__chip kb-bio__chip--${event.resolved ? "resolved" : "unresolved"}`}
              title={
                event.resolved
                  ? "resolved against the local git history at capture time"
                  : "not resolved — sha prefix only"
              }
            >
              {event.resolved ? "resolved" : "unresolved"}
            </span>
            <span className="kb-bio__ago">{relativeAge(event.unix)}</span>
          </div>
          {event.subject && <p className="kb-bio__excerpt">{event.subject}</p>}
        </>
      );
    }
    case "comments": {
      const parts: string[] = [];
      if (event.openCount > 0) parts.push(`${event.openCount} open`);
      if (event.resolvedCount > 0)
        parts.push(`${event.resolvedCount} resolved`);
      return (
        <button
          type="button"
          className="kb-bio__head kb-bio__head--btn"
          data-kb-act="story-comments"
          onClick={onComments}
          disabled={!onComments}
        >
          <span className="kb-bio__kindlbl kb-bio__kindlbl--comments">
            Comments
          </span>
          <span className="kb-bio__title">{parts.join(" · ")}</span>
          <span className="kb-bio__ago">{relativeAge(event.unix)}</span>
        </button>
      );
    }
    case "version": {
      return (
        <button
          type="button"
          className="kb-bio__head kb-bio__head--btn"
          data-kb-act="story-versions"
          onClick={onVersions}
          disabled={!onVersions}
        >
          <span className="kb-bio__kindlbl kb-bio__kindlbl--version">
            Version
          </span>
          <span className="kb-bio__title">{event.label || event.short}</span>
          <span className="kb-bio__ago">{relativeAge(event.unix)}</span>
        </button>
      );
    }
  }
}

// The commit sha: copies the FULL prefix shown to the clipboard with toast
// feedback (invariant #32).
function CopyShaChip({ sha }: { sha: string }) {
  return (
    <button
      type="button"
      className="kb-bio__sha"
      data-kb-act="copy-sha"
      title="copy sha"
      aria-label="copy sha"
      onClick={() => {
        navigator.clipboard
          ?.writeText(sha)
          .then(() => toast.ok("sha copied"))
          .catch(() => toast.err("couldn't copy sha"));
      }}
    >
      {sha}
    </button>
  );
}
