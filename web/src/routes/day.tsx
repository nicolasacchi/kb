// The Day page, `/day?d=YYYY-MM-DD`: what happened on one day, project by project. The day is one of the
// browser's own time zone, so its two ends are worked out here and the daemon needs no zone. Everything is
// counted or quoted by `GET /api/changes?detail=day`; nothing is scored and nothing is summed up in words.

import { useCallback, useEffect, useMemo, useRef, useState, type ReactElement } from "react";
import { useLocation, useNavigate, useSearchParams } from "react-router-dom";
import { IconBtn } from "@kb/ui/IconBtn";
import { Icon } from "@kb/ui/icons";
import { LoadingRows } from "@kb/ui/LoadingRows";
import { PageHeader } from "@kb/ui/PageHeader";
import { StateCard } from "@kb/ui/StateCard";
import type { ChangesResponse } from "../api/changes";
import type { UsageProjectRow } from "../api/generated/UsageProjectRow";
import { DayCard } from "../components/day/DayCard";
import { WorklogTabs } from "../components/nav/SectionTabs";
import { useIdentity } from "../hooks/useArtifactHost";
import { useDay, useDayPlan } from "../hooks/useDay";
import { useDocumentTitle } from "../hooks/useDocumentTitle";
import { useNowTick } from "../hooks/useNowTick";
import { useScrollRestoration } from "../hooks/useScrollRestoration";
import {
  COMMIT_NOTE,
  dayHref,
  dayMarkdown,
  dayWindow,
  headline,
  leftOut,
  longDay,
  nearDay,
  parseDay,
  planByProject,
  planNote,
  shiftDay,
  todayKey,
  wantsLook,
} from "../lib/day";
import { isEditableTarget } from "../lib/keymap";
import { formatHistoryTime } from "../lib/time";
import { toast } from "../lib/toast";
import { tryWriteClipboardText } from "../terminal/clipboard";
import "../styles/day.css";

/** A dialog on top has the keyboard. */
const LAYER = 'dialog[open], [role="dialog"][aria-modal="true"]';

/** The cards of one day. Mounted anew for each day, so what was folded on one says nothing about the next. */
function Projects({ resp, plan }: { resp: ChangesResponse; plan: ReadonlyMap<string, UsageProjectRow> }): ReactElement {
  const [picked, setPicked] = useState<Readonly<Record<string, boolean>>>({});
  // Decided when a project first shows: a later answer must not unfold a card under the reader's eyes.
  const first = useRef(new Map<string, boolean>());
  for (const p of resp.projects) {
    if (!first.current.has(p.project)) first.current.set(p.project, wantsLook(p) || resp.projects.length === 1);
  }
  const isOpen = (project: string): boolean => picked[project] ?? first.current.get(project) ?? false;
  const toggle = useCallback((project: string, open: boolean) => setPicked((all) => ({ ...all, [project]: open })), []);
  const allOpen = resp.projects.every((p) => isOpen(p.project));
  return (
    <>
      {resp.projects.length > 1 && (
        <button
          type="button"
          className="kb-day__btn kb-day__all"
          data-testid="day-all"
          onClick={() => setPicked(Object.fromEntries(resp.projects.map((p) => [p.project, !allOpen])))}
        >
          {allOpen ? "Fold all" : "Unfold all"}
        </button>
      )}
      {resp.projects.map((p) => (
        <DayCard key={p.project} p={p} plan={plan.get(p.project)} open={isOpen(p.project)} onToggle={toggle} />
      ))}
    </>
  );
}

export default function DayRoute(): ReactElement {
  const navigate = useNavigate();
  const loc = useLocation();
  const [params] = useSearchParams();
  const now = useNowTick(60_000);
  const today = todayKey(now);
  // Without `?d`, or with one that is no day, the page is today and moves on at midnight.
  const day = parseDay(params.get("d")) ?? today;
  const future = day > today;
  const live = day === today;
  const win = useMemo(() => dayWindow(day), [day]);
  const { resp, failed, busy, readAt, refresh } = useDay(win, live, !future);
  const admitted = useIdentity()?.terminal_admitted === true;
  const plan = useDayPlan(win, live, admitted && !future);
  const used = useMemo(() => planByProject(plan.reply), [plan.reply]);

  const near = nearDay(day, today);
  useDocumentTitle(live ? "Day" : `Day · ${day}`);
  useScrollRestoration(loc.pathname + loc.search);

  const go = useCallback((key: string) => navigate(dayHref(key, today)), [navigate, today]);
  const step = useCallback(
    (by: 1 | -1) => {
      // There is nothing after today; from a day ahead both ways lead back.
      if (by === 1 && day >= today) return;
      go(day > today ? today : shiftDay(day, by));
    },
    [day, today, go],
  );
  // `[` and `]`, as `lib/keymap.ts` says (scope "day"). On the window, so the switch for single keys covers them.
  useEffect(() => {
    const onKey = (e: KeyboardEvent): void => {
      if (e.key !== "[" && e.key !== "]") return;
      if (e.metaKey || e.ctrlKey || e.altKey || e.defaultPrevented) return;
      if (isEditableTarget(e.target) || document.querySelector(LAYER) !== null) return;
      e.preventDefault();
      step(e.key === "]" ? 1 : -1);
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [step]);

  // An answer without totals is of a daemon from before days: it has everything since then in it, not the day.
  const known = resp?.totals !== undefined;
  const empty = known && resp.projects.length === 0;
  const copy = async (): Promise<void> => {
    if (resp === undefined) return;
    if (await tryWriteClipboardText(dayMarkdown(resp, day, used))) toast.ok("The day is copied as Markdown");
    else toast.err("Not copied: this browser does not allow it here");
  };

  const notes = known ? leftOut(resp) : [];
  if (plan.failed) notes.push("kb could not read what the projects used of the plan.");
  const aboutPlan = planNote(plan.reply);

  let body: ReactElement;
  if (future) {
    body = (
      <StateCard
        kind="empty"
        title="This day has not begun"
        reason="There is nothing to show for a day ahead."
        actions={[{ label: "Go to today", key: "today", onClick: () => go(today) }]}
      />
    );
  } else if (resp === undefined && failed) {
    body = (
      <StateCard
        kind="degraded"
        title="Cannot read this day"
        reason="The daemon did not answer."
        cli={`kb changes --day ${day}`}
        actions={[{ label: "Try again", key: "retry", onClick: refresh }]}
      />
    );
  } else if (resp === undefined) {
    body = <LoadingRows rows={5} rowHeight="var(--day-head-h)" label="Loading the day" />;
  } else if (!known) {
    body = (
      <StateCard kind="mismatch" title="This daemon does not know days yet" reason="Update kb on the host, then open this page again." />
    );
  } else if (empty) {
    body = (
      <StateCard
        kind="empty"
        title={live ? "Nothing recorded yet today" : "Nothing recorded on this day"}
        reason="A conversation shows here when its first turn is saved."
        actions={[{ label: "Go to the day before", key: "previous", onClick: () => step(-1) }]}
      />
    );
  } else {
    body = <Projects key={day} resp={resp} plan={used} />;
  }

  return (
    <div className="kb-page kb-page--pad kb-day" data-testid="day-view">
      <WorklogTabs />
      <PageHeader
        size="title"
        title="Day"
        className="kb-day__head"
        meta={
          <span className="kb-day__date" data-testid="day-date" aria-live="polite">
            {near !== null && <strong>{near}, </strong>}
            <time dateTime={day}>{longDay(day)}</time>
          </span>
        }
        actions={
          <>
            <IconBtn label="Previous day" icon={<Icon.ArrowLeft aria-hidden="true" />} keys="[" testId="day-prev" className="kb-day__btn" onClick={() => step(-1)} />
            {/* Not `disabled`: they keep the focus they may hold. */}
            <button type="button" className="kb-day__btn" data-testid="day-today" aria-disabled={live || undefined} onClick={() => !live && go(today)}>
              Today
            </button>
            <IconBtn
              label="Next day"
              icon={<Icon.Arrow aria-hidden="true" />}
              keys="]"
              testId="day-next"
              className="kb-day__btn"
              aria-disabled={day >= today || undefined}
              onClick={() => step(1)}
            />
            <button
              type="button"
              className="kb-day__btn"
              data-testid="day-copy"
              title="Copy the day as Markdown text"
              aria-disabled={!known || empty || undefined}
              onClick={() => known && !empty && void copy()}
            >
              <Icon.Copy aria-hidden="true" />
              Copy
            </button>
          </>
        }
      />
      {/* The line is there before its words, so nothing below it moves. */}
      <p className="kb-day__headline" data-testid="day-headline">
        {known ? headline(resp) : ""}
      </p>
      {resp !== undefined && failed && (
        <p className="kb-day__note" role="status" data-testid="day-stale">
          <Icon.Warn aria-hidden="true" width={14} height={14} />
          Not up to date: this was read at {formatHistoryTime(Math.floor(readAt / 1000))}.
          <button type="button" className="kb-day__btn" aria-disabled={busy || undefined} onClick={() => !busy && refresh()}>
            Try again
          </button>
        </p>
      )}
      {notes.length > 0 && (
        <ul className="kb-day__notes" data-testid="day-notes" aria-label="What is not on this page">
          {notes.map((n) => (
            <li key={n}>{n}</li>
          ))}
        </ul>
      )}
      <div className="kb-day__projects">{body}</div>
      {known && !empty && (
        <footer className="kb-day__foot">
          {(resp.totals?.commits ?? 0) > 0 && <p>{COMMIT_NOTE}</p>}
          {aboutPlan !== null && <p>{aboutPlan}</p>}
        </footer>
      )}
    </div>
  );
}
