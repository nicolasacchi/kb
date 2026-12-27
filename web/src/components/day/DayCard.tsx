// One project of the Day page: its name and sums on a head that folds the card, then what waits, the
// conversations with their commits, what was written down, and the slate.

import { useId, useMemo, type ReactElement } from "react";
import { Link } from "react-router-dom";
import { Icon } from "@kb/ui/icons";
import { tellApart } from "@kb/ui/tellApart";
import type { ChangesProject, ChangesSession } from "../../api/changes";
import type { UsageProjectRow } from "../../api/generated/UsageProjectRow";
import { artifactHref } from "../../lib/artifactHref";
import {
  closingWords,
  moreConversations,
  planWords,
  plural,
  projectFacts,
  sessionFacts,
  slatePosts,
  waitingCount,
  writtenWords,
} from "../../lib/day";
import { sessionTurnUrl, sessionsProjectUrl } from "../../lib/sessionsUrl";
import { launchHarnessLabel } from "../../lib/termLaunch";
import { formatHistoryTime } from "../../lib/time";
import { RunBadge } from "../../terminal/hub/RunBadge";
import { runOfLive } from "../../terminal/hub/runState";
import { buildHubUrl } from "../../terminal/hub/termHub";

const slateHref = (slug: string): string => `/slates/${encodeURIComponent(slug)}`;

function Conversation({ s, apart }: { s: ChangesSession; apart: string | null }): ReactElement {
  const closing = closingWords(s);
  const failed = (s.checks?.failed ?? 0) > 0;
  const more = s.commits_total - s.commits.length;
  return (
    <li className="kb-day__talk" data-testid="day-conversation">
      <div className="kb-day__talkhead">
        <Link to={sessionTurnUrl(s.session_id, null)} className="kb-day__name" dir="auto">
          {s.display_name}
          {apart !== null && <span className="kb-day__apart"> ({apart})</span>}
        </Link>
        {s.worktree !== undefined && (
          <span className="kb-day__copy" title={`In the folder ${s.worktree}`} dir="auto">
            {s.worktree}
          </span>
        )}
        {s.live !== undefined && <RunBadge run={runOfLive({ state: s.live, blocked: s.blocked === true })} />}
        {s.term !== undefined && (
          <Link to={buildHubUrl({ id: s.term })} className="kb-day__door" aria-label={`Terminal of ${s.display_name}`}>
            <Icon.TerminalHub aria-hidden="true" />
            <span>Terminal</span>
          </Link>
        )}
      </div>
      <p className="kb-day__facts">
        {failed && <Icon.X className="kb-day__failed" aria-hidden="true" width={12} height={12} />}
        {sessionFacts(s).join(" · ")}
      </p>
      {closing !== "" && (
        <p className="kb-day__closing" dir="auto">
          {closing}
        </p>
      )}
      {(s.commits.length > 0 || more > 0) && (
        <ul className="kb-day__commits" aria-label={`Commits of ${s.display_name}`}>
          {s.commits.map((c, i) => (
            <li key={c.sha ?? i}>
              {c.sha && <code>{c.sha.slice(0, 7)}</code>}
              <span dir="auto">{c.subject ?? "No subject recorded"}</span>
            </li>
          ))}
          {more > 0 && <li className="kb-day__more">{plural(more, s.commits.length > 0 ? "more commit" : "commit")} not listed</li>}
        </ul>
      )}
    </li>
  );
}

function Waiting({ p }: { p: ChangesProject }): ReactElement | null {
  const w = p.waiting;
  if (w === undefined) return null;
  const moreAsks = w.asks_total - w.asks.length;
  return (
    <section className="kb-day__waiting" aria-label={`Waiting for you in ${p.label}`} data-testid="day-waiting">
      <h3 className="kb-day__h3">
        <Icon.Warn aria-hidden="true" width={14} height={14} />
        Waiting for you
      </h3>
      <ul>
        {w.sessions.map((b) => (
          <li key={b.session_id}>
            <Link to={b.term !== undefined ? buildHubUrl({ id: b.term }) : sessionTurnUrl(b.session_id, null)} className="kb-day__ask" dir="auto">
              {b.question ?? "It needs an answer."}
            </Link>
            <span className="kb-day__from">
              {b.name}, {launchHarnessLabel(b.harness)}
            </span>
          </li>
        ))}
        {w.asks.map((a) => (
          <li key={`${a.slug}:${a.seq}`}>
            <Link to={slateHref(a.slug)} className="kb-day__ask" dir="auto">
              {a.line}
            </Link>
            <span className="kb-day__from">
              {a.who}, slate {a.slug}
            </span>
          </li>
        ))}
        {moreAsks > 0 && (
          <li>
            <Link to={slateHref(w.asks[0]?.slug ?? p.project)} className="kb-day__ask">
              {plural(moreAsks, "more question")}
            </Link>
          </li>
        )}
      </ul>
    </section>
  );
}

function Written({ p }: { p: ChangesProject }): ReactElement | null {
  const w = p.written;
  if (w === undefined) return null;
  const more = w.memories + w.documents - w.items.length;
  return (
    <section className="kb-day__written" aria-label={`Written down in ${p.label}`} data-testid="day-written">
      <h3 className="kb-day__h3">
        Written down <span className="kb-day__count">{writtenWords(w)}</span>
      </h3>
      <ul>
        {w.items.map((i) => (
          <li key={`${i.kb}:${i.id}`}>
            <Link to={artifactHref(i.kb, i.source_relative)} className="kb-day__doc" dir="auto">
              {i.title}
            </Link>
          </li>
        ))}
        {more > 0 && <li className="kb-day__more">{more} more</li>}
      </ul>
    </section>
  );
}

export interface DayCardProps {
  p: ChangesProject;
  /** What the project used of the plan; absent where nobody knows. */
  plan?: UsageProjectRow;
  open: boolean;
  onToggle: (project: string, open: boolean) => void;
}

export function DayCard({ p, plan, open, onToggle }: DayCardProps): ReactElement {
  const body = useId();
  const facts = projectFacts(p);
  const waiting = waitingCount(p);
  const failed = (p.checks?.failed ?? 0) > 0;
  const posts = slatePosts(p);
  const more = moreConversations(p);
  const apart = useMemo(
    () =>
      tellApart(
        p.sessions.map((s) => ({
          name: s.display_name,
          hints: [launchHarnessLabel(s.harness), formatHistoryTime(s.started_at, "hhmm-only"), s.session_id.slice(-6)],
        })),
      ),
    [p.sessions],
  );
  return (
    <section className="kb-day__card" data-testid="day-project" data-open={open ? "true" : "false"}>
      <h2 className="kb-day__h2">
        <button type="button" className="kb-day__fold" aria-expanded={open} aria-controls={body} onClick={() => onToggle(p.project, !open)}>
          <Icon.Chevron className="kb-day__chev" aria-hidden="true" />
          <span className="kb-day__label" dir="auto">
            {p.label}
          </span>
          {waiting > 0 && (
            <span className="kb-day__flag">
              <Icon.Warn aria-hidden="true" width={12} height={12} />
              {waiting} waiting for you
            </span>
          )}
          <span className="kb-day__sums">
            {/* The mark for the eye; the word is in the sums. */}
            {failed && <Icon.X className="kb-day__failed" aria-hidden="true" width={12} height={12} />}
            {[...facts, ...(plan !== undefined ? [planWords(plan)] : [])].join(" · ")}
          </span>
        </button>
      </h2>
      <div id={body} className="kb-day__body" hidden={!open}>
        {/* A folded card has nothing in it: a day can hold hundreds of rows. */}
        {open && (
          <>
            <Waiting p={p} />
            {p.sessions.length > 0 && (
              <ul className="kb-day__talks" aria-label={`Conversations of ${p.label}`}>
                {p.sessions.map((s, i) => (
                  <Conversation key={`${s.kb}:${s.session_id}`} s={s} apart={apart[i]} />
                ))}
              </ul>
            )}
            {more !== null && (
              <Link to={p.project ? sessionsProjectUrl(p.project) : "/sessions"} className="kb-day__door">
                {more}
              </Link>
            )}
            <Written p={p} />
            {posts > 0 && p.slate && (
              <Link to={slateHref(p.slate.slug)} className="kb-day__door">
                {plural(posts, "post")} on the slate
              </Link>
            )}
          </>
        )}
      </div>
    </section>
  );
}
