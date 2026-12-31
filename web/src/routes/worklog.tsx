// The Worklog, `/sessions`: what was done in the last 7 days, project by project, and the door to go on with each
// conversation. `?days=1` shows one day, `?d=YYYY-MM-DD` other days than the ones that end today. The days are those
// of the browser's own time zone, so their two ends are worked out here and the daemon needs no zone. Everything is
// counted or quoted by `GET /api/changes?detail=day&fold=short`; nothing is scored and nothing is summed up in words.
//
// `?group=<id>` shows one named group of terminals in the place of the days: all its sessions, of any day
// (`NamedGroupView`). A daemon without groups has no such address and no control for it.
//
// It is a page of the past. What runs now is on the Terminals page; here it is one line that leads there. A caller
// without terminals has no such page, so the list of what runs stands at the top of this one.

import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState, type ReactElement } from "react";
import { Link, Navigate, useLocation, useNavigate, useSearchParams } from "react-router-dom";
import { IconBtn } from "@kb/ui/IconBtn";
import { Icon } from "@kb/ui/icons";
import { LoadingRows } from "@kb/ui/LoadingRows";
import { Menu, type MenuItem } from "@kb/ui/Menu";
import { PageHeader } from "@kb/ui/PageHeader";
import { StateCard, type StateAction } from "@kb/ui/StateCard";
import { OpenTermsProvider } from "../components/ContinueInTerminal";
import { GroupPicker, NamedGroupView } from "../components/worklog/NamedGroupView";
import { BoardsLine, RunningLine } from "../components/worklog/WorklogAside";
import { WorklogFound } from "../components/worklog/WorklogFound";
import { rowIds } from "../components/worklog/WorklogFamily";
import { ANY_ROW, GROUP_ROW, WorklogGroup, type RowPlace } from "../components/worklog/WorklogGroup";
import { useWorklogSearch } from "../components/worklog/useWorklogSearch";
import { useIdentity } from "../hooks/useArtifactHost";
import { useDay, useDayPlan } from "../hooks/useDay";
import { useDocumentTitle } from "../hooks/useDocumentTitle";
import { useFirstDraw } from "../hooks/useFirstDraw";
import { useIsMobile } from "../hooks/useIsMobile";
import { useLiveSessions } from "../hooks/useLiveSessions";
import { useNowTick } from "../hooks/useNowTick";
import { useRowLetters, useRowRoving } from "../hooks/useRowRoving";
import { useScrollRestoration } from "../hooks/useScrollRestoration";
import {
  commitNote,
  cutShort,
  dayMarkdown,
  dayWindow,
  onlyProject,
  parseDay,
  planByProject,
  planNote,
  shiftDay,
  todayKey,
  unread,
  whatWasDone,
} from "../lib/day";
import { resultsEntry } from "../lib/foundPlace";
import { isEditableTarget } from "../lib/keymap";
import { withKb } from "../lib/navItems";
import { movedAddress, sessionsUrl, type SessionsPlace, type WorklogDays } from "../lib/sessionsUrl";
import { formatHistoryTime } from "../lib/time";
import { toast } from "../lib/toast";
import { tryWriteClipboardText } from "../terminal/clipboard";
import { ElsewhereGroup } from "../terminal/hub/ElsewhereGroup";
import { SearchForm } from "../terminal/hub/SearchForm";
import { useGroups } from "../terminal/groups/useGroups";
import { splitChips } from "../terminal/hub/splitChips";
import "../styles/worklog.css";

/** A dialog on top has the keyboard. */
const LAYER = 'dialog[open], [role="dialog"][aria-modal="true"]';
const SEARCH_LABEL = "Search past conversations";
const NOTHING: never[] = [];

interface Chip {
  id: string;
  label: string;
}

/** Every project of the days as a link, the chosen one always in view. */
function ProjectChips({ lead, projects, active, to, phone }: { lead: ReactElement | null; projects: readonly Chip[]; active: string | null; to: (project: string | null) => string; phone: boolean }): ReactElement {
  const navigate = useNavigate();
  const labels = new Map(projects.map((p) => [p.id, p.label]));
  const ids = projects.map((p) => p.id);
  // A phone has one line that scrolls.
  const { shown, more } = phone ? { shown: ids, more: NOTHING as string[] } : splitChips(ids, active);
  const chip = (id: string | null, label: string): ReactElement => (
    <Link
      key={id ?? ""}
      to={to(id)}
      className={`kb-hub__chip${active === id ? " is-on" : ""}`}
      aria-current={active === id ? "true" : undefined}
      data-testid="worklog-chip"
      dir="auto"
    >
      {label}
    </Link>
  );
  const items: MenuItem[] = more.map((id) => ({ id: `project-${id}`, label: labels.get(id) ?? id, onSelect: () => navigate(to(id)) }));
  return (
    <nav className="kb-hub__filters kb-wlog__chips" aria-label="Projects" data-testid="worklog-chips">
      {lead}
      {chip(null, "All projects")}
      {shown.map((id) => chip(id, labels.get(id) ?? id))}
      {items.length === 0 ? null : (
        <Menu
          items={items}
          surfaceLabel="More projects"
          trigger={(ctx) => (
            <button
              ref={ctx.ref}
              id={ctx.triggerId}
              type="button"
              className="kb-hub__chip kb-hub__chip--more"
              data-testid="worklog-chip-more"
              aria-label={`${items.length} more projects`}
              title="More projects"
              {...ctx.aria}
              onClick={ctx.toggle}
            >
              +{items.length}
            </button>
          )}
        />
      )}
    </nav>
  );
}

function Worklog(): ReactElement {
  const navigate = useNavigate();
  const loc = useLocation();
  const [params] = useSearchParams();
  const phone = useIsMobile();
  const now = useNowTick(60_000);
  const identity = useIdentity();
  const known = identity !== null;
  const admitted = identity?.terminal_admitted === true;

  const today = todayKey(now);
  const days: WorklogDays = params.get("days") === "1" ? 1 : 7;
  // Without `?d`, or with one that is no day or has not begun, the last day is today and moves on at midnight.
  const asked = parseDay(params.get("d")) ?? today;
  const last = asked > today ? today : asked;
  const live = last === today;
  const project = params.get("project") || null;
  const kb = params.get("kb");
  const from = loc.pathname + loc.search;

  const groups = useGroups();
  const groupId = params.get("group") || null;
  // A daemon without groups ignores the parameter: the days are shown.
  const inGroup = groupId !== null && (groups.pending || groups.known || groups.failed);

  const win = useMemo(() => dayWindow(last, days), [last, days]);
  const all = useDay(win, live, { enabled: !inGroup });
  const inAll = useMemo(() => (project === null || all.resp === undefined ? null : onlyProject(all.resp, project)), [all.resp, project]);
  // The answer for all projects is cut at so many of them: one that is not in it is asked for by its name.
  const apart = !inGroup && project !== null && all.resp !== undefined && inAll === null;
  const one = useDay(win, live, { project: project ?? undefined, enabled: apart });
  const read = apart ? one : all;
  const resp = apart ? one.resp : (inAll ?? all.resp);
  const { failed, busy, readAt, refresh } = read;

  const plan = useDayPlan(win, live, admitted && days === 1 && !inGroup);
  const used = useMemo(() => planByProject(plan.reply), [plan.reply]);

  // What runs stands above the days for a caller without terminals. Drawn after them it would push them down.
  const { loading: liveLoading } = useLiveSessions();
  const waiting = useFirstDraw(resp === undefined && !failed, !known || (!admitted && liveLoading));

  useDocumentTitle("Worklog");
  useScrollRestoration(from);

  /** This page at another place; what is not named stays as it is, today is not written. */
  const to = useCallback(
    (at: SessionsPlace): string => {
      const next = { days, d: last, project, ...at };
      return withKb(sessionsUrl({ ...next, d: next.d === today ? null : next.d }), kb);
    },
    [days, last, project, today, kb],
  );
  // The day the last step went to. The address changes before the page is drawn again: a second key pressed in
  // between has to start from where the first one went, or it is lost.
  const at = useRef(last);
  useLayoutEffect(() => {
    at.current = last;
  }, [last, loc.key]);
  const step = useCallback(
    (by: 1 | -1) => {
      // There is nothing after today: the last step is a shorter one.
      if (by === 1 && at.current >= today) return;
      const day = shiftDay(at.current, by * days);
      at.current = day > today ? today : day;
      navigate(to({ d: at.current }));
    },
    [days, today, navigate, to],
  );
  // `[` and `]`, as `lib/keymap.ts` says (scope "sessions"). On the window, so the switch for single keys covers them.
  useEffect(() => {
    const onKey = (e: KeyboardEvent): void => {
      if (e.key !== "[" && e.key !== "]") return;
      if (inGroup || e.metaKey || e.ctrlKey || e.altKey || e.defaultPrevented) return;
      if (isEditableTarget(e.target) || document.querySelector(LAYER) !== null) return;
      e.preventDefault();
      step(e.key === "]" ? 1 : -1);
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [step, inGroup]);

  // The arrow back of a found conversation names the entry it was found in.
  const entry = resultsEntry(loc.state) ?? loc.key;
  const search = useWorklogSearch(entry, params.get("q") ?? "", known ? admitted : null);
  const searching = search.found.k !== "idle";
  // On a phone the field is behind an icon, and there from the start when the address has words for it.
  const [fieldOpen, setFieldOpen] = useState(false);
  const field = !phone || fieldOpen || searching || search.value !== "";
  // On a phone what runs now stands beside the page's name, where there is always room: a line of its own would be
  // empty most of the time, and would push the days down when something starts.
  const aside = !phone || (known && !admitted);

  // An answer without totals is of a daemon from before days: it has everything since then in it, not the days.
  const old = all.resp !== undefined && all.resp.totals === undefined;
  const projects = resp?.projects ?? NOTHING;
  const active = project === null ? null : (projects[0]?.project ?? project);
  const chips = useMemo(() => {
    const out: Chip[] = (all.resp?.projects ?? []).filter((p) => p.project !== "").map((p) => ({ id: p.project, label: p.label }));
    if (active !== null && !out.some((c) => c.id === active)) out.push({ id: active, label: one.resp?.projects[0]?.label ?? active });
    return out;
  }, [all.resp, one.resp, active]);

  const ids = useMemo(() => projects.flatMap((p) => rowIds(p.sessions)), [projects]);
  const { stop, listProps } = useRowRoving(ids, GROUP_ROW);
  useRowLetters(ANY_ROW);
  const place = useMemo<RowPlace>(() => ({ today, from, admitted, phone }), [today, from, admitted, phone]);

  const ready = !inGroup && resp !== undefined && !old && projects.length > 0;
  // One control, drawn only where there is a group to choose.
  const picker =
    groups.open.length + groups.closed.length === 0 ? null : (
      <GroupPicker
        open={groups.open}
        closed={groups.closed}
        current={inGroup ? groupId : null}
        phone={phone}
        onPick={(id) => navigate(id === null ? to({ project: null }) : withKb(sessionsUrl({ days, group: id }), kb))}
      />
    );
  const copy = async (): Promise<void> => {
    if (resp === undefined) return;
    if (await tryWriteClipboardText(dayMarkdown(resp, last, days, used))) toast.ok("Copied as text");
    else toast.err("Not copied: this browser does not allow it here");
  };

  const before: StateAction = { label: days === 1 ? "Show the day before" : "Show the 7 days before", key: "before", onClick: () => step(-1) };
  let body: ReactElement;
  if (old) {
    body = <StateCard kind="mismatch" title="This daemon does not know days yet" reason="Update kb on the host, then open this page again." />;
  } else if (resp === undefined && failed) {
    body = (
      <StateCard
        kind="degraded"
        title="Cannot read the worklog"
        reason="The daemon did not answer."
        actions={[{ label: "Try again", key: "retry", onClick: refresh }]}
      />
    );
  } else if (resp === undefined || waiting) {
    body = <LoadingRows rows={6} rowHeight="var(--wlog-row-h)" label="Loading the worklog" />;
  } else if (projects.length === 0) {
    body = (
      <StateCard
        kind="empty"
        title={days === 7 ? "Nothing was done in these 7 days." : live ? "Nothing was done today." : "Nothing was done on this day."}
        actions={project === null ? [before] : [before, { label: "All projects", key: "all", onClick: () => navigate(to({ project: null })) }]}
      />
    );
  } else {
    body = (
      <>
        <div className="kb-wlog__groups" {...listProps}>
          {projects.map((p) => (
            <WorklogGroup
              key={p.project}
              p={p}
              href={p.project === "" ? null : to({ project: p.project })}
              byDay={days === 7 && p.project !== "" ? to({ days: 1, project: p.project }) : null}
              plan={days === 1 ? used.get(p.project) : undefined}
              commits={days === 1}
              stop={stop}
              place={place}
            />
          ))}
        </div>
        <button type="button" className="kb-wlog__btn kb-wlog__before" data-testid="worklog-before" onClick={before.onClick}>
          {before.label}
        </button>
        <footer className="kb-wlog__foot" data-testid="worklog-foot">
          {cutShort(resp).map((n) => (
            <p key={n}>{n}</p>
          ))}
          {days === 1 && projects.some((p) => p.commit_count > 0) ? <p>{commitNote(1)}</p> : null}
          {days === 1 && planNote(plan.reply) !== null ? <p>{planNote(plan.reply)}</p> : null}
        </footer>
      </>
    );
  }

  const missing = resp === undefined || old ? [] : unread(resp);
  if (days === 1 && plan.failed) missing.push("kb could not read what the projects used of the plan.");

  const menu: MenuItem[] = [
    {
      id: "copy",
      label: "Copy as text",
      icon: <Icon.Copy aria-hidden="true" />,
      disabled: !ready,
      attrs: { "data-testid": "worklog-copy" },
      onSelect: () => void copy(),
    },
  ];
  const length = (n: WorklogDays, label: string): ReactElement => (
    <Link className="kb-wlog__len" to={to({ days: n })} aria-current={days === n ? "true" : undefined} data-testid={`worklog-days-${n}`}>
      {label}
    </Link>
  );

  return (
    <div className="kb-page kb-page--pad kb-wlog" data-testid="worklog-view" data-days={days}>
      <PageHeader
        size="title"
        title="Worklog"
        className="kb-wlog__pagehead"
        meta={
          inGroup ? undefined : (
            <span data-testid="worklog-when" aria-live="polite">
              {whatWasDone(last, days, today)}
            </span>
          )
        }
        actions={
          <>
            {inGroup ? null : (
              <>
                <span className="kb-wlog__switch" role="group" aria-label="How many days" data-testid="worklog-switch">
                  {length(1, "Day")}
                  {length(7, "7 days")}
                </span>
                <IconBtn label="Earlier" keys="[" icon={<Icon.ArrowLeft aria-hidden="true" />} testId="worklog-earlier" className="kb-wlog__btn" onClick={() => step(-1)} />
                {/* Not `disabled`: it keeps the focus it may hold. */}
                <IconBtn
                  label="Later"
                  keys="]"
                  icon={<Icon.Arrow aria-hidden="true" />}
                  testId="worklog-later"
                  className="kb-wlog__btn"
                  aria-disabled={live || undefined}
                  onClick={() => step(1)}
                />
              </>
            )}
            {phone ? (
              <IconBtn
                label={SEARCH_LABEL}
                icon={<Icon.Search aria-hidden="true" />}
                testId="worklog-search-toggle"
                className="kb-wlog__btn"
                aria-expanded={field}
                onClick={() => {
                  // What was typed goes with the field: words nobody sees would look like an empty page.
                  if (field) search.type("");
                  setFieldOpen(!field);
                }}
              />
            ) : null}
            <Menu align="end" items={menu} trigger={{ label: "More", icon: <Icon.More aria-hidden="true" />, className: "kb-wlog__btn", testId: "worklog-menu" }} />
            {phone && known && admitted ? <RunningLine /> : null}
          </>
        }
      />
      {field || aside ? (
        <div className="kb-wlog__tools">
          {field ? (
            <SearchForm label={SEARCH_LABEL} testId="worklog-search" value={search.value} autoFocus={phone && fieldOpen} onChange={search.type} onSubmit={search.submit} />
          ) : null}
          {/* Its room is there before anybody knows what it says. */}
          {aside ? <div className="kb-wlog__aside">{!known ? null : admitted ? <RunningLine /> : <BoardsLine />}</div> : null}
        </div>
      ) : null}
      {known && !admitted && !waiting && !inGroup ? <ElsewhereGroup now={now} phone={phone} open everywhere id="running-elsewhere" /> : null}
      {searching ? (
        <WorklogFound found={search.found} text={search.text} admitted={admitted} entry={entry} />
      ) : inGroup && groupId !== null ? (
        <>
          <nav className="kb-hub__filters kb-wlog__chips" aria-label="Group">
            {picker}
          </nav>
          <NamedGroupView
            id={groupId}
            groups={groups}
            project={project}
            whole={withKb(sessionsUrl({ days, group: groupId }), kb)}
            back={to({ project: null })}
            from={from}
            admitted={admitted}
          />
        </>
      ) : (
        <>
          <ProjectChips lead={picker} projects={chips} active={active} to={(p) => to({ project: p })} phone={phone} />
          {resp !== undefined && failed ? (
            <p className="kb-wlog__stale" role="status" data-testid="worklog-stale">
              <Icon.Warn aria-hidden="true" width={14} height={14} />
              Not up to date: this was read at {formatHistoryTime(Math.floor(readAt / 1000))}.
              <button type="button" className="kb-wlog__btn" aria-disabled={busy || undefined} onClick={() => !busy && refresh()}>
                Try again
              </button>
            </p>
          ) : null}
          {missing.length === 0 ? null : (
            <ul className="kb-wlog__missing" data-testid="worklog-missing" aria-label="What is not on this page">
              {missing.map((n) => (
                <li key={n}>{n}</li>
              ))}
            </ul>
          )}
          {body}
        </>
      )}
    </div>
  );
}

/** `/sessions`, and `/day` which was a page of its own: an address of an earlier page goes where its content is now. */
export default function WorklogRoute(): ReactElement {
  const loc = useLocation();
  const moved = movedAddress(loc.pathname, loc.search);
  if (moved !== null) return <Navigate replace to={moved + loc.hash} state={loc.state} />;
  return (
    <OpenTermsProvider>
      <Worklog />
    </OpenTermsProvider>
  );
}
