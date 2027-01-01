// "Similar sessions" on the page of a session: conversations that began with the same question. Closed until he opens
// it, and nothing is asked before. An excerpt is conversation text and is drawn as text.

import { useState, type ReactElement } from "react";
import { Link } from "react-router-dom";
import { useSimilarSessions } from "../../hooks/useSimilarSessions";
import { ageText } from "../../lib/memoryWords";

/** `prompt`: how this session began; null while that is read. `wanted`: the address names this section. */
export function SimilarSection({ sid, prompt, project, wanted }: { sid: string; prompt: string | null; project: string | undefined; wanted: boolean }): ReactElement {
  const [open, setOpen] = useState(wanted);
  const q = useSimilarSessions(sid, prompt ?? "", project, open);
  return (
    <details id="sec-similar" data-testid="session-sec-similar" className="kb-sp__sec" open={wanted} onToggle={(e) => setOpen(e.currentTarget.open)}>
      <summary className="kb-sp__sum">
        <h2>Similar sessions</h2>
      </summary>
      <div className="kb-sp__body">
        {prompt === "" ? (
          <p className="kb-sp__caption">This session has no first prompt to compare.</p>
        ) : q.isError && q.data === undefined ? (
          <p className="kb-sp__caption" role="alert">
            Could not look for them.{" "}
            <button type="button" className="kb-sp__more" onClick={() => void q.refetch()}>
              Try again
            </button>
          </p>
        ) : q.data === undefined ? (
          <p className="kb-sp__caption">Loading</p>
        ) : q.data.length === 0 ? (
          <p className="kb-sp__caption">No similar session was found.</p>
        ) : (
          <ul className="kb-sp__list" data-testid="session-similar">
            {q.data.map((s) => (
              <li key={`${s.kb}/${s.session_id}`}>
                <Link to={`/sessions/${encodeURIComponent(s.session_id)}`}>{s.display_name}</Link>
                <span className="kb-sp__meta">
                  {" "}
                  {[ageText(s.age_days), s.committed ? "committed" : "", s.stale ? "stale" : ""].filter(Boolean).join(", ")}
                </span>
                {/* The excerpt is the helper's then, not this session's. */}
                {s.helper_session_id ? <p className="kb-sp__caption">Found in a sub-agent of it: {s.helper_name}</p> : null}
                {s.ways ? <p className="kb-sp__caption">The same conversation went on in: {s.ways.map((w) => w.display_name).join(", ")}</p> : null}
                {s.summary ? <p className="kb-sp__caption">{s.summary}</p> : null}
              </li>
            ))}
          </ul>
        )}
      </div>
    </details>
  );
}
