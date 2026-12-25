// "Who used it": the tokens of the last 5 hours or 7 days by project and by session, opened from the
// plan strip. A panel under the strip on a desktop, a sheet on a phone. The words carry the figures;
// the bar repeats the share. It opens on the plan it was asked for, with all plans as a choice.

import { useEffect, useMemo, useRef, useState, type MouseEvent, type ReactElement } from "react";
import { Link, useNavigate } from "react-router-dom";
import type { UsageBySessionReply } from "../../api/generated/UsageBySessionReply";
import type { UsageProjectRow } from "../../api/generated/UsageProjectRow";
import type { UsageSpan } from "../../api/usageBySession";
import { Meter } from "../charts";
import { isEndedRow } from "../hub/hubActions";
import { HubSheet } from "../hub/HubSheet";
import { buildHubUrl, FROM_HUB_STATE, type HubRow } from "../hub/termHub";
import { sessionHref } from "../rail/knowledge/knowledgeRows";
import { clock, providerName } from "./limitsModel";
import { RefreshButton } from "./RefreshButton";
import { useUsageBySession } from "./useUsageBySession";
import {
  GUIDE,
  SPANS,
  costWords,
  kindWords,
  nameSessions,
  notCovered,
  planChoices,
  plural,
  sessionDetail,
  tokenWords,
  usedWords,
  type NamedSession,
} from "./whoUsedModel";

type View = "sessions" | "projects";
const VIEWS: readonly { view: View; label: string }[] = [
  { view: "sessions", label: "Sessions" },
  { view: "projects", label: "Projects" },
];

/** Follow a link of the panel. The sheet closes first; the panel needs nothing. */
type Follow = ((to: string, state: unknown) => void) | null;

function Switch<T extends string>({ label, value, options, onPick }: {
  label: string;
  value: T;
  options: readonly { value: T; label: string }[];
  onPick: (v: T) => void;
}): ReactElement {
  return (
    <div className="kb-who__switch" role="group" aria-label={label}>
      {options.map((o) => (
        <button key={o.value} type="button" className="kb-who__pick" aria-pressed={o.value === value} onClick={() => onPick(o.value)}>
          {o.label}
        </button>
      ))}
    </div>
  );
}

function SessionLine({ s, term, follow }: { s: NamedSession; term: string | undefined; follow: Follow }): ReactElement {
  const to = term === undefined ? sessionHref(s.row.session_id) : buildHubUrl({ id: term });
  const state: unknown = term === undefined ? undefined : FROM_HUB_STATE;
  const onClick = (e: MouseEvent): void => {
    if (follow === null || e.button !== 0 || e.metaKey || e.ctrlKey || e.shiftKey || e.altKey) return;
    e.preventDefault();
    follow(to, state);
  };
  return (
    <li className="kb-who__row" data-testid="who-used-row" data-session={s.row.session_id}>
      <span className="kb-who__name">
        <Link to={to} state={state} onClick={onClick} title={term === undefined ? "Open the session" : "Open its terminal"}>
          <bdi>{s.name}</bdi>
        </Link>
        {s.apart !== null ? <span className="kb-who__apart">{s.apart}</span> : null}
      </span>
      <span className="kb-who__words">{usedWords(s.row.tokens, s.row.share_pct)}</span>
      <Meter decorative value={s.row.share_pct} className="kb-who__bar" />
      <span className="kb-who__more">{sessionDetail(s.row)}</span>
      <span className="kb-who__more">
        {kindWords(s.row.tokens)}
        {s.row.cost_usd !== null ? `, ${costWords(s.row.cost_usd)}` : ""}
      </span>
    </li>
  );
}

function ProjectLine({ p }: { p: UsageProjectRow }): ReactElement {
  return (
    <li className="kb-who__row" data-testid="who-used-row" data-project={p.project}>
      <span className="kb-who__name">
        <bdi>{p.label}</bdi>
      </span>
      <span className="kb-who__words">{usedWords(p.tokens, p.share_pct)}</span>
      <Meter decorative value={p.share_pct} className="kb-who__bar" />
      <span className="kb-who__more">
        {plural(p.sessions, "session")}, {kindWords(p.tokens)}
        {p.cost_usd !== null ? `, ${costWords(p.cost_usd)}` : ""}
      </span>
    </li>
  );
}

function Answer({ reply, plan, view, rows, follow }: {
  reply: UsageBySessionReply;
  plan: string | null;
  view: View;
  rows: readonly HubRow[];
  follow: Follow;
}): ReactElement {
  // A terminal that runs is the better door to its session, and its name is the one people know.
  const terms = useMemo(() => new Map(rows.flatMap((r) => (r.term.session_id && !isEndedRow(r) ? [[r.term.session_id, r] as const] : []))), [rows]);
  const named = useMemo(() => nameSessions(reply.sessions, new Map([...terms].map(([sid, r]) => [sid, r.title]))), [reply, terms]);
  const listed = view === "sessions" ? named.length : reply.projects.length;
  const more = (view === "sessions" ? reply.sessions_total : reply.projects_total) - listed;
  const span = SPANS.find((s) => s.span === reply.window)?.label ?? reply.window;
  return (
    <>
      <p className="kb-who__sum" data-testid="who-used-sum">
        {tokenWords(reply.tokens.total)} {plan === null ? "on all plans" : `on ${providerName(plan)}`} in the last {span}
        {reply.cost_usd !== null ? `, ${costWords(reply.cost_usd)} as the agents report it` : ""}. As of {clock(new Date(reply.as_of * 1000))}.
      </p>
      {listed === 0 ? (
        <p className="kb-limits__note">No tokens counted in this time.</p>
      ) : (
        <ul className="kb-who__rows" data-testid="who-used-rows">
          {view === "sessions"
            ? named.map((s) => <SessionLine key={s.row.session_id} s={s} term={terms.get(s.row.session_id)?.term.id} follow={follow} />)
            : reply.projects.map((p) => <ProjectLine key={p.project} p={p} />)}
        </ul>
      )}
      {more > 0 ? <p className="kb-limits__note">And {plural(more, view === "sessions" ? "session" : "project")} with less.</p> : null}
      <ul className="kb-who__left" data-testid="who-used-left-out" aria-label="Not in these figures">
        {notCovered(reply, plan).map((line) => (
          <li key={line}>{line}</li>
        ))}
      </ul>
    </>
  );
}

export interface WhoUsedProps {
  /** The plan it was opened for; null for all. */
  first: string | null;
  /** The providers of the strip's plans. */
  strip: readonly string[];
  /** The terminals of the page, for names and links. */
  rows: readonly HubRow[];
  phone: boolean;
  id: string;
  onClose: () => void;
}

function Body({ first, strip, rows, follow }: Pick<WhoUsedProps, "first" | "strip" | "rows"> & { follow: Follow }): ReactElement {
  const [span, setSpan] = useState<UsageSpan>("5h");
  const [view, setView] = useState<View>("sessions");
  const [plan, setPlan] = useState<string | null>(first);
  const { reply, failed, busy, refresh } = useUsageBySession(span, plan);
  const choices = planChoices(strip, reply, plan);
  let answer: ReactElement;
  if (reply) answer = <Answer reply={reply} plan={plan} view={view} rows={rows} follow={follow} />;
  else {
    let why = "Reading the tokens";
    if (reply === null) why = "This daemon cannot say. It is older than this page.";
    else if (failed) why = "The daemon did not answer.";
    answer = <p className="kb-limits__note">{why}</p>;
  }
  return (
    <>
      <p className="kb-limits__note">{GUIDE}</p>
      <div className="kb-who__switches">
        <Switch label="Time" value={span} options={SPANS.map((s) => ({ value: s.span, label: s.label }))} onPick={setSpan} />
        <Switch label="By" value={view} options={VIEWS.map((v) => ({ value: v.view, label: v.label }))} onPick={setView} />
        {/* "" stands for all plans: no provider has an empty id. */}
        <Switch
          label="Plan"
          value={plan ?? ""}
          options={choices.map((c) => ({ value: c.provider ?? "", label: c.name }))}
          onPick={(v) => setPlan(v === "" ? null : v)}
        />
      </div>
      <div className="kb-who__answer" aria-busy={busy} data-testid="who-used-answer">
        {answer}
      </div>
      <div className="kb-limits__foot">
        <RefreshButton busy={busy} onClick={refresh} testId="who-used-refresh" />
        {failed && reply ? <span className="kb-limits__note">The last read failed.</span> : null}
      </div>
    </>
  );
}

const TITLE = "Who used it";

export function WhoUsed({ phone, id, onClose, ...body }: WhoUsedProps): ReactElement {
  const navigate = useNavigate();
  const heading = useRef<HTMLHeadingElement | null>(null);
  // The panel opens below what was pressed, so the reader goes with it. The sheet does that itself.
  useEffect(() => {
    heading.current?.focus();
  }, []);
  if (phone) {
    return (
      <HubSheet title={TITLE} id="kb-who-used-sheet" onClose={onClose}>
        {({ dismiss }) => (
          <div className="kb-who kb-who--sheet" data-testid="who-used">
            <Body {...body} follow={(to, state) => dismiss(() => navigate(to, { state }))} />
          </div>
        )}
      </HubSheet>
    );
  }
  return (
    <div className="kb-who kb-limits__all" id={id} role="region" aria-label={TITLE} data-testid="who-used">
      <div className="kb-who__head">
        <h2 className="kb-limits__plan" ref={heading} tabIndex={-1}>
          {TITLE}
        </h2>
        <button type="button" className="kb-limits__btn" data-testid="who-used-close" onClick={onClose}>
          Close
        </button>
      </div>
      <Body {...body} follow={null} />
    </div>
  );
}
