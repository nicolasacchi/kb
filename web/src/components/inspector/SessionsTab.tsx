import { useMemo, useState } from "react";
import { useQueryClient } from "@tanstack/react-query";
import { Link } from "react-router-dom";
import { LoadingRows } from "@kb/ui/LoadingRows";
import { PanelFold, PanelRows, PanelSection } from "@kb/ui/SidePanel";
import type { DocSummary } from "../../api/client";
import { useArtifactSessions, type useSessionDetail } from "../../hooks/useSessions";
import { artifactHref } from "../../lib/artifactHref";
import { commitBadge, harnessGlyph } from "../../lib/sessionChips";
import { sessionColorFor } from "../../lib/sessionColor";
import { sessionPresence } from "../../lib/sessionPresence";
import { sessionTurnUrl } from "../../lib/sessionsUrl";
import { timeAgo } from "../../lib/time";
import BiographyTab from "../BiographyTab";
import PromptPanel from "../PromptPanel";
import SessionGap, { type SessionAnswer } from "./SessionGap";

type OwnSession = { harness: string; commit_count: number; ended_at: number };

export default function SessionsTab({
  kb,
  doc,
  isSession,
  session,
  detail,
  answer,
  onComments,
  onVersions,
}: {
  kb: string;
  doc: DocSummary;
  /** The document is itself the record of a session. */
  isSession: boolean;
  /** That session, once known. */
  session?: OwnSession | null;
  detail: ReturnType<typeof useSessionDetail>;
  answer: SessionAnswer;
  onComments?: () => void;
  onVersions?: () => void;
}) {
  const [story, setStory] = useState(false);
  const [prompt, setPrompt] = useState(false);
  return (
    <>
      {isSession ? (
        <Produced session={session ?? null} memories={detail.memories} answer={answer} />
      ) : (
        <Touched kb={kb} artifactId={doc.id} />
      )}
      <PanelFold title="Everything that happened" testId="rail-story" open={story} onOpen={setStory}>
        <BiographyTab kb={kb} doc={doc} onComments={onComments} onVersions={onVersions} />
      </PanelFold>
      <PanelFold title="The first request" testId="rail-prompt" open={prompt} onOpen={setPrompt}>
        <PromptPanel kb={kb} artifactId={doc.id} />
      </PanelFold>
    </>
  );
}

function Produced({
  session,
  memories,
  answer,
}: {
  session: OwnSession | null;
  memories: ReturnType<typeof useSessionDetail>["memories"];
  answer: SessionAnswer;
}) {
  const presence = session && sessionPresence(session);
  const commits = session && commitBadge(session.commit_count);
  return (
    <PanelSection title="Memories this session wrote" note={memories.length > 0 ? memories.length : undefined}>
      {session && presence && (
        <p className="kb-panel__meta">
          <span title={session.harness}>{harnessGlyph(session.harness)}</span> {commits && <span>{commits} </span>}
          <span data-testid="session-inspector-presence" data-presence={presence.status}>
            {presence.copy}
          </span>
        </p>
      )}
      {answer.is !== "here" ? (
        <SessionGap answer={answer} />
      ) : memories.length === 0 ? (
        <p className="kb-panel__hint">No memory is known from this session.</p>
      ) : (
        <PanelRows
          items={memories}
          what="memories"
          row={(m) => (
            <li key={`${m.kb}:${m.id}`} className="kb-panel__row">
              <Link className="kb-panel__name" to={artifactHref(m.kb, m.source_relative)}>
                {m.title || m.id}
              </Link>
            </li>
          )}
        />
      )}
    </PanelSection>
  );
}

type Touch = { read: boolean; wrote: boolean; edited: boolean; authored: boolean };

// "Wrote" counts making it: an explicit write, or the session the document
// names as its own, which may have written it without a tool call.
const FILTERS: { key: string; label: string; has: (s: Touch) => boolean }[] = [
  { key: "all", label: "All", has: () => true },
  { key: "wrote", label: "Wrote", has: (s) => s.wrote || s.authored },
  { key: "edited", label: "Edited", has: (s) => s.edited },
  { key: "read", label: "Read", has: (s) => s.read },
];

const whatItDid = (s: Touch): string =>
  [s.authored && "Created it", s.wrote && !s.authored && "Wrote", s.edited && "Edited", s.read && "Read"]
    .filter(Boolean)
    .join(", ");

/// Every session that worked on this document, by what it did. Matched on the
/// document's own id from the tool calls (#11), so no row is a guess by name.
function Touched({ kb, artifactId }: { kb: string; artifactId: string }) {
  const queryClient = useQueryClient();
  const { sessions, writtenBy, loading } = useArtifactSessions(kb, artifactId);
  const [filter, setFilter] = useState("all");
  const filters = useMemo(
    () =>
      FILTERS.map((f) => ({ ...f, n: sessions.filter(f.has).length })).filter((f) => f.key === "all" || f.n > 0),
    [sessions],
  );
  const chosen = filters.find((f) => f.key === filter) ?? filters[0]!;
  return (
    <PanelSection title="Sessions that worked on this document" note={sessions.length > 0 ? sessions.length : undefined}>
      {loading ? (
        <LoadingRows rows={3} rowHeight="48px" label="Loading the sessions" />
      ) : writtenBy === undefined ? (
        // No answer, and none on its way.
        <div className="kb-panel__tools" role="alert">
          <span className="kb-panel__err">The sessions could not be loaded.</span>
          <button
            type="button"
            className="kb-panel__btn"
            onClick={() => void queryClient.refetchQueries({ queryKey: ["artifact-sessions", kb, artifactId] })}
          >
            Try again
          </button>
        </div>
      ) : sessions.length === 0 ? (
        <p className="kb-panel__hint">No session is known for this document.</p>
      ) : (
        <>
          {filters.some((f) => f.n < sessions.length) && (
            <div className="kb-panel__tools" role="group" aria-label="Show the sessions that">
              {filters.map((f) => (
                <button key={f.key} type="button" className="kb-panel__btn" aria-pressed={f === chosen} onClick={() => setFilter(f.key)}>
                  {f.label} {f.n}
                </button>
              ))}
            </div>
          )}
          <PanelRows
            key={chosen.key}
            items={sessions.filter(chosen.has)}
            what="sessions"
            row={(s) => {
              // What came of it: a commit says more than a decision. Nothing for one that only read.
              const outcome = s.commits?.[0]?.subject ?? s.decisions?.[0]?.answer ?? s.decisions?.[0]?.prompt ?? null;
              return (
                <li key={`${s.kb}:${s.session_id}`} className="kb-panel__row">
                  <div className="kb-panel__rowhead kb-pinsp__sess-head">
                    <span className="kb-pinsp__session-dot" style={{ background: sessionColorFor(s.session_id) }} aria-hidden="true" />
                    <Link className="kb-panel__name" to={sessionTurnUrl(s.session_id, null)}>
                      {s.display_name}
                    </Link>
                  </div>
                  <span className="kb-panel__meta">
                    {[whatItDid(s), timeAgo(s.started_at)].filter(Boolean).join(" · ")}
                  </span>
                  {s.first_user_prompt && <span className="kb-panel__meta kb-pinsp__clamp">{s.first_user_prompt}</span>}
                  {outcome && <span className="kb-panel__meta kb-pinsp__clamp">→ {outcome}</span>}
                </li>
              );
            }}
          />
        </>
      )}
    </PanelSection>
  );
}
