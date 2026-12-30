// LSC-4 — the "Now" band: three live lanes (in progress / waiting on you /
// finished) rendered above the /sessions day-buckets (design §7 "the human
// interface"). Deliberately NOT a new route/dashboard — §10's recorded
// refusal ("don't rebuild a terminal dashboard") is why this lives inside
// the existing /sessions page instead.
//
// Purely presentational: `sessions.tsx` calls `useLiveSessions()` and the
// shared `now` tick (`useNowTick`, already threaded through the page) and
// passes them in — same split CodeRefsSection.tsx follows (fetch/hook
// plumbing stays with the caller; this file just renders). Kept in its own
// file (rather than inline in the ~2000-line sessions.tsx, which already
// hosts many local sub-components) specifically so it gets direct,
// lightweight component coverage without mounting the whole route.
//
// The row action is "copy the resume command" — ONE primary action (design
// §7). It copies the row's OWN precomputed `resume` string, which comes from
// `kb_core::sessions::resume_command`, the one per-harness table the CLI,
// live-status and the sessions inspector share (AH3). The SPA never builds it,
// and a non-loopback reader gets it without `--cwd`.
//
// FUWEBOPEN — the row TITLE is a link to the session page (`/sessions/<sid>`,
// carrying `state.from` like the list inspector's "open page" link), so a
// live session is reachable before its first capture lands. A row that
// carries `term`, for a caller the terminal tier is admitted for
// (`terminalAdmitted`, from `GET /api/identity`), also gets an "Open
// terminal" link to the page's `#sec-terminal` section. Links only: no
// terminal panel is mounted on this list (T14: the panel mounts after an
// explicit click on the session page).

import { useEffect, useState, type ReactNode } from "react";
import { Link, useLocation } from "react-router-dom";
import { Icon } from "@kb/ui/icons";
import { AttentionMark } from "@kb/ui/AttentionMark";
import { IconBtn } from "@kb/ui/IconBtn";
import { Notice } from "@kb/ui/Notice";
import { StateMark, type StateMarkState } from "@kb/ui/StateMark";
import { useIsMobile } from "../hooks/useIsMobile";
import { IconLink } from "./sessions/IconLink";
import LiveSessionRow from "./LiveSessionRow";
import SnoozeControl from "./SnoozeControl";
import SessionTakeLine from "./SessionTakeLine";
import type { SessionTake } from "../lib/slateLanes";
import { getNowView, setNowView, type NowView } from "../lib/nowViewPref";
import { Info } from "./sessions/Info";
import { plainMarkdown } from "../lib/plainMarkdown";
import { relativeAge } from "../lib/time";
import { harnessGlyph } from "../lib/sessionChips";
import { needWord } from "../terminal/needs/needsYou";
import type { LiveStatusRow } from "../api/sessions";
import {
  backgroundLabel,
  BACKGROUND_TITLE,
  blockedLabel,
  blockedSince,
  bucketLiveSessions,
  isLongWait,
  isPresumedEnded,
  isStalled,
  LAST_TOOL_TITLE,
  lastToolLabel,
  liveHonestyKind,
  liveHonestyLabel,
  liveHonestyTitle,
  FINISHED_LANE_CAP,
  folderDisplayLabel,
  groupLiveByFolder,
  isResuming,
  liveSummary,
  UNKNOWN_FOLDER_LABEL,
  type FolderGroup,
} from "../lib/liveSessionLanes";

type LaneKind = "blocked" | "progress" | "waiting" | "resuming" | "finished";

// PH2-SES-A - on a phone each lane is a collapsible 44 px header (a button inside the lane's `<h3>`) with a
// mark and a count. "Needs you" (blocked) starts open, the rest closed; the body stays MOUNTED while closed
// (`hidden`), so a lane's rows keep their state and a test can still address them. Desktop markup is untouched.
const PHONE_MARK: Record<LaneKind, { state: StateMarkState } | { attention: "asks" | "finished" }> = {
  blocked: { attention: "asks" },
  progress: { state: "working" },
  waiting: { state: "idle" },
  resuming: { state: "idle" },
  finished: { attention: "finished" },
};

const BLOCKED_CAPTION = "Agents waiting on a permission prompt or a question";
const WAITING_CAPTION = "Across all projects, not just this list";
const RESUMING_CAPTION = "Background agents still running; the session wakes itself when they report back";

function LaneHead({
  kind,
  label,
  count,
  phone,
  open,
  onToggle,
  bodyId,
  caption,
}: {
  kind: LaneKind;
  label: string;
  count: number;
  phone: boolean;
  open: boolean;
  onToggle: () => void;
  bodyId: string;
  /** DK-SESS-A - desktop: the lane's caption, behind an info button in the head (the text stays in the DOM). */
  caption?: { text: string; testId?: string };
}) {
  const m = PHONE_MARK[kind];
  if (!phone) {
    // DK-SESS-A - a mark (shape, never colour alone), the name, the count and, where the lane has one, the caption
    // behind an info button.
    return (
      <div className="kb-now__lane-head">
        <h3 className="kb-now__lane-title">
          {"state" in m ? <StateMark state={m.state} /> : <AttentionMark kind={m.attention} />}
          <span className="kb-now__lane-label">{label}</span>
          <span className="kb-now__lane-count">{count}</span>
        </h3>
        {caption && (
          <Info label={`About ${label}`} captionTestId={caption.testId} captionClassName="kb-now__lane-caption">
            {caption.text}
          </Info>
        )}
      </div>
    );
  }
  return (
    <h3 className="kb-now__lane-head">
      <button
        type="button"
        className="kb-now__lane-toggle"
        aria-expanded={open}
        aria-controls={bodyId}
        data-testid={`now-lane-${kind}-toggle`}
        onClick={onToggle}
      >
        {"state" in m ? <StateMark state={m.state} /> : <AttentionMark kind={m.attention} />}
        <span className="kb-now__lane-label">{label}</span>
        <span className="kb-now__lane-count">{count}</span>
        <Icon.Chevron aria-hidden="true" className="kb-now__lane-chev" />
      </button>
    </h3>
  );
}

export default function LiveSessionsNowBand({
  rows,
  now,
  terminalAdmitted = false,
  fetchError = false,
  takes,
}: {
  rows: LiveStatusRow[];
  now: number;
  /// `terminal_admitted` from `GET /api/identity`; gates the "Open
  /// terminal" link (a row's `term` alone grants nothing).
  terminalAdmitted?: boolean;
  /// GLANCE3: the live-status read is failing; the rows shown are the last ones held.
  fetchError?: boolean;
  /// Live slate takes by exact session id, from the caller's slates query.
  takes?: ReadonlyMap<string, SessionTake>;
}) {
  const phone = useIsMobile();
  const [openLanes, setOpenLanes] = useState<Partial<Record<LaneKind, boolean>>>({ blocked: true });
  const [view, setView] = useState<NowView>(() => getNowView());
  const chooseView = (v: NowView) => {
    setView(v);
    setNowView(v);
  };
  const errorNotice = fetchError ? (
    <Notice tone="warn" attrs={{ "data-testid": "now-fetch-error" }}>
      Live sessions could not be refreshed; showing the last data received.
    </Notice>
  ) : null;
  if (view === "folder") {
    return (
      <FolderBand
        rows={rows}
        now={now}
        terminalAdmitted={terminalAdmitted}
        phone={phone}
        view={view}
        onView={chooseView}
        errorNotice={errorNotice}
        takes={takes}
      />
    );
  }
  const lanes = bucketLiveSessions(rows);
  const empty =
    lanes.blocked.length === 0 &&
    lanes.inProgress.length === 0 &&
    lanes.waiting.length === 0 &&
    lanes.resuming.length === 0 &&
    lanes.finished.length === 0;
  // A quiet fleet costs zero visual noise — the whole band collapses.
  if (empty) return errorNotice;
  const finishedCaption =
    lanes.finishedTotal > FINISHED_LANE_CAP
      ? {
          text: `showing ${lanes.finished.length} most recent of ${lanes.finishedTotal} — the day-buckets below list the rest`,
          testId: phone ? undefined : "now-lane-finished-caption",
        }
      : undefined;
  const isOpen = (k: LaneKind) => openLanes[k] === true;
  const toggle = (k: LaneKind) => setOpenLanes((o) => ({ ...o, [k]: !o[k] }));
  // Desktop: the body is the lane's own children, as always. Phone: one wrapper that can be `hidden`.
  const body = (k: LaneKind, children: ReactNode) =>
    phone ? (
      <div id={`kb-now-body-${k}`} className="kb-now__lane-body" hidden={!isOpen(k)}>
        {children}
      </div>
    ) : (
      children
    );
  const head = (k: LaneKind, label: string, count: number, caption?: { text: string; testId?: string }) => (
    <LaneHead
      kind={k}
      label={label}
      count={count}
      phone={phone}
      open={isOpen(k)}
      onToggle={() => toggle(k)}
      bodyId={`kb-now-body-${k}`}
      caption={caption}
    />
  );
  // The caption line, drawn in the lane body on a phone only: on a desktop it rides the head's info button.
  const captionLine = (text: string, testId?: string) =>
    phone ? (
      <div className="kb-now__lane-caption" {...(testId ? { "data-testid": testId } : {})}>
        {text}
      </div>
    ) : null;
  return (
    <>
    {errorNotice}
    <h2 className="kb-now__heading">Live sessions</h2>
    <NowViewBar view={view} onView={chooseView} />
    <div className="kb-now" data-testid="sessions-now-band" aria-label="live sessions">
      {lanes.blocked.length > 0 && (
        <section
          id="kb-now-blocked"
          className="kb-now__lane kb-now__lane--blocked"
          data-testid="now-lane-blocked"
        >
          {head("blocked", "Needs you", lanes.blocked.length, { text: BLOCKED_CAPTION, testId: "now-lane-blocked-caption" })}
          {body(
            "blocked",
            <>
              {captionLine(BLOCKED_CAPTION, "now-lane-blocked-caption")}
              <ol className="kb-now__rows">
                {lanes.blocked.map((r) => (
                  <LiveRow
                    key={r.session_id}
                    row={r}
                    now={now}
                    kind="blocked"
                    terminalAdmitted={terminalAdmitted}
                    phone={phone}
                    takes={takes}
                  />
                ))}
              </ol>
            </>,
          )}
        </section>
      )}
      {lanes.inProgress.length > 0 && (
        <section className="kb-now__lane kb-now__lane--progress" data-testid="now-lane-progress">
          {head("progress", "In progress", lanes.inProgress.length)}
          {body(
            "progress",
            <ol className="kb-now__rows">
              {lanes.inProgress.map((r) => (
                <LiveRow
                  key={r.session_id}
                  row={r}
                  now={now}
                  kind="progress"
                  terminalAdmitted={terminalAdmitted}
                  phone={phone}
                  takes={takes}
                />
              ))}
            </ol>,
          )}
        </section>
      )}
      {lanes.waiting.length > 0 && (
        <section
          id="kb-now-waiting"
          className="kb-now__lane kb-now__lane--waiting"
          data-testid="now-lane-waiting"
        >
          {head("waiting", "Waiting on you", lanes.waiting.length, { text: WAITING_CAPTION, testId: "now-lane-waiting-caption" })}
          {body(
            "waiting",
            <>
              {captionLine(WAITING_CAPTION, "now-lane-waiting-caption")}
              <ol className="kb-now__rows">
                {lanes.waiting.map((r) => (
                  <LiveRow
                    key={r.session_id}
                    row={r}
                    now={now}
                    kind="waiting"
                    terminalAdmitted={terminalAdmitted}
                    phone={phone}
                    takes={takes}
                  />
                ))}
              </ol>
            </>,
          )}
        </section>
      )}
      {lanes.resuming.length > 0 && (
        <section
          id="kb-now-resuming"
          className="kb-now__lane kb-now__lane--resuming"
          data-testid="now-lane-resuming"
        >
          {head("resuming", "Resuming on their own", lanes.resuming.length, { text: RESUMING_CAPTION, testId: "now-lane-resuming-caption" })}
          {body(
            "resuming",
            <>
              {captionLine(RESUMING_CAPTION, "now-lane-resuming-caption")}
              <ol className="kb-now__rows">
                {lanes.resuming.map((r) => (
                  <LiveRow
                    key={r.session_id}
                    row={r}
                    now={now}
                    kind="resuming"
                    terminalAdmitted={terminalAdmitted}
                    phone={phone}
                    takes={takes}
                  />
                ))}
              </ol>
            </>,
          )}
        </section>
      )}
      {lanes.finished.length > 0 && (
        <section className="kb-now__lane kb-now__lane--finished" data-testid="now-lane-finished">
          {head("finished", "Finished", lanes.finished.length, finishedCaption)}
          {body(
            "finished",
            <>
              {finishedCaption && captionLine(finishedCaption.text, finishedCaption.testId)}
              <ol className="kb-now__rows">
                {lanes.finished.map((r) => (
                  <LiveRow
                    key={r.session_id}
                    row={r}
                    now={now}
                    kind="finished"
                    terminalAdmitted={terminalAdmitted}
                    phone={phone}
                    takes={takes}
                  />
                ))}
              </ol>
            </>,
          )}
        </section>
      )}
    </div>
    </>
  );
}

const NOW_VIEW_OPTIONS: { value: NowView; label: string }[] = [
  { value: "folder", label: "By folder" },
  { value: "state", label: "By state" },
];

/// The By folder / By state switch: a two-button group, remembered in this browser. Deliberately NOT the shared
/// ViewBar: the sessions page is pinned to exactly one `[data-kb-viewbar]` and one `.kb-ses__metaline`, and this
/// band appears on that page whenever a session is live.
function NowViewBar({ view, onView }: { view: NowView; onView: (v: NowView) => void }) {
  return (
    <div className="kb-nowf__viewbar" data-testid="now-view-bar">
      <div role="group" aria-label="Group live sessions" className="kb-nowf__seg" data-testid="now-view-toggle">
        {NOW_VIEW_OPTIONS.map((o) => (
          <button
            key={o.value}
            type="button"
            className="kb-nowf__seg-btn"
            aria-pressed={view === o.value}
            onClick={() => onView(o.value)}
          >
            {o.label}
          </button>
        ))}
      </div>
    </div>
  );
}

const FOLDER_CAPTION =
  "Folders are matched by name here, so two checkouts with the same folder name are shown together.";

/// "By folder": the live rows grouped by project folder, blocked first. Composition only: the grouping, the
/// order and the counts are pure functions in `lib/liveSessionLanes.ts`; the row is `LiveSessionRow`.
function FolderBand({
  rows,
  now,
  terminalAdmitted,
  phone,
  view,
  onView,
  errorNotice,
  takes,
}: {
  rows: LiveStatusRow[];
  now: number;
  terminalAdmitted: boolean;
  phone: boolean;
  view: NowView;
  onView: (v: NowView) => void;
  errorNotice: ReactNode;
  takes?: ReadonlyMap<string, SessionTake>;
}) {
  const { groups, mergedByName } = groupLiveByFolder(rows);
  // A quiet fleet costs zero visual noise, as in By state: no toggle, no summary and no empty card. The design
  // asked for an honest empty card; LiveSessionsNowBand.test.tsx ("renders nothing (no wrapper element) when there
  // are no rows", on main before this unit, default view) pins that the band renders nothing, and the page has its
  // own empty state, so the card is deliberately not drawn.
  if (groups.length === 0) return <>{errorNotice}</>;
  const sum = liveSummary(rows);
  // The Header chip's deep links (`#kb-now-blocked`, `#kb-now-waiting`, `#kb-now-resuming`) land on the first
  // row of that kind, in page order.
  const anchors = new Map<string, string>(); // session id -> the anchor id it carries
  const taken = new Set<string>();
  for (const g of groups) {
    for (const r of g.rows) {
      const id =
        r.blocked === true && (r.state === "working" || r.state === "stalled")
          ? "kb-now-blocked"
          : r.state === "waiting" || r.state === "cold"
            ? isResuming(r)
              ? "kb-now-resuming"
              : "kb-now-waiting"
            : null;
      if (id && !taken.has(id)) {
        taken.add(id);
        anchors.set(r.session_id, id);
      }
    }
  }
  const hasBlocked = taken.has("kb-now-blocked");
  const scrollToBlocked = () => {
    document.getElementById("kb-now-blocked")?.scrollIntoView?.({ block: "center", behavior: "smooth" });
  };
  return (
    <div className="kb-nowf" data-testid="sessions-now-band" data-now-view="folder" aria-label="live sessions">
      {errorNotice}
      <h2 className="kb-now__heading">Live sessions</h2>
      <div className="kb-nowf__top">
      <NowViewBar view={view} onView={onView} />
      <div className="kb-nowf__summary" data-testid="now-summary">
          {hasBlocked && sum.needYou > 0 ? (
            <button type="button" className="kb-nowf__needyou" data-testid="now-summary-needyou" onClick={scrollToBlocked}>
              {sum.needYou} {needWord(sum.needYou)}
            </button>
          ) : (
            <span data-testid="now-summary-needyou">
              {sum.needYou} {needWord(sum.needYou)}
            </span>
          )}
          <span data-testid="now-summary-working">{sum.working} working</span>
          <span data-testid="now-summary-idle">{sum.idle} idle</span>
      </div>
      </div>
      {mergedByName && (
        <p className="kb-nowf__caption" data-testid="now-folder-caption">
          {FOLDER_CAPTION}
        </p>
      )}
      {/* GLANCE4: the groups sit in their own wrapper so the sticky top bar keeps the whole band as its containing
          block while the wrapper lays the groups out in columns on a wide screen. */}
      <div className="kb-nowf__groups">
        {groups.map((g) => (
          <FolderGroupSection
            key={g.key}
            group={g}
            now={now}
            terminalAdmitted={terminalAdmitted}
            phone={phone}
            anchors={anchors}
            takes={takes}
          />
        ))}
      </div>
    </div>
  );
}

function FolderGroupSection({
  group,
  now,
  terminalAdmitted,
  phone,
  anchors,
  takes,
}: {
  group: FolderGroup;
  now: number;
  terminalAdmitted: boolean;
  phone: boolean;
  anchors: Map<string, string>;
  takes?: ReadonlyMap<string, SessionTake>;
}) {
  const [all, setAll] = useState(false);
  // Phone: the group head is a 44 px toggle; a folder with a blocked row starts open, the rest closed (the body
  // stays mounted, `hidden`, like the lanes). Desktop: a plain heading, every group open.
  const [userOpen, setUserOpen] = useState<boolean | null>(null);
  // A deep link (`#kb-now-waiting`, `#kb-now-blocked`) to a row in this group opens it, so the target is visible.
  const ownsHash = useHashOwner(anchors, group.rows);
  // The hash forces the group open when it starts to name one of its rows (even past a user collapse); the user
  // can collapse it again afterwards.
  useEffect(() => {
    if (ownsHash) setUserOpen(true);
  }, [ownsHash]);
  const open = userOpen ?? (group.blocked > 0 || ownsHash);
  const bodyId = `kb-nowf-body-${group.key.replace(/[^a-zA-Z0-9_-]/g, "_")}`;
  const shown = all || group.hiddenFinished === 0 ? group.rows : group.rows.slice(0, group.rows.length - group.hiddenFinished);
  const title = folderDisplayLabel(group);
  return (
    <section
      className={`kb-nowf__group${group.blocked > 0 ? " has-blocked" : ""}`}
      data-testid="nowf-group"
      data-folder={group.unknown ? UNKNOWN_FOLDER_LABEL : group.label}
      aria-label={title}
    >
      <h3 className="kb-nowf__group-head">
        {phone ? (
          <button
            type="button"
            className="kb-nowf__group-toggle"
            aria-expanded={open}
            aria-controls={bodyId}
            data-testid="nowf-group-toggle"
            onClick={() => setUserOpen(!open)}
          >
            <span className="kb-nowf__group-name" data-testid="nowf-group-name">
              {title}
            </span>
            <span className="kb-nowf__group-count">{group.rows.length}</span>
            {group.blocked > 0 ? (
              <span className="kb-nowf__group-needyou" data-testid="nowf-group-needyou">
                {group.blocked} {needWord(group.blocked)}
              </span>
            ) : null}
            <Icon.Chevron aria-hidden="true" className="kb-nowf__group-chev" />
          </button>
        ) : (
          <>
            <span className="kb-nowf__group-name" data-testid="nowf-group-name" title={group.parent ? `${group.parent}/${group.label}` : group.label}>
              {title}
            </span>
            <span className="kb-nowf__group-count">{group.rows.length}</span>
          </>
        )}
      </h3>
      <div id={bodyId} className="kb-nowf__group-body" hidden={phone && !open}>
      <ol className="kb-nowf__rows">
        {shown.map((r) => {
          return (
            <LiveSessionRow
              key={r.session_id}
              row={r}
              now={now}
              terminalAdmitted={terminalAdmitted}
              phone={phone}
              anchorId={anchors.get(r.session_id)}
              takes={takes}
            />
          );
        })}
      </ol>
      {group.hiddenFinished > 0 && (
        <button
          type="button"
          className="kb-nowf__showmore"
          data-testid="nowf-show-more"
          aria-expanded={all}
          onClick={() => setAll((v) => !v)}
        >
          {all ? "show fewer finished" : `show ${group.hiddenFinished} more finished`}
        </button>
      )}
      </div>
    </section>
  );
}

function LiveRow({
  row,
  now,
  kind,
  terminalAdmitted,
  phone,
  takes,
}: {
  row: LiveStatusRow;
  now: number;
  kind: LaneKind;
  terminalAdmitted: boolean;
  phone: boolean;
  takes?: ReadonlyMap<string, SessionTake>;
}) {
  const location = useLocation();
  const pageTo = `/sessions/${encodeURIComponent(row.session_id)}`;
  const from = location.pathname + location.search;
  const honesty = liveHonestyKind(row);
  // Primary identifier: project (the thing the operator actually scans
  // for) when known, else title/cwd/id as honest fallbacks. Secondary line
  // prefers the title/last-line — whichever wasn't already used as the
  // primary — so the two lines never repeat the same fact.
  const primary = row.project || row.title || row.cwd || row.session_id;
  const lastLine = row.last_line ? plainMarkdown(row.last_line) : undefined;
  const secondary = row.project && row.title ? row.title : lastLine;
  const elapsed = relativeAge(kind === "blocked" ? blockedSince(row) : row.since_unix, now);
  // OL IDEA4 — what a quiet agent-held row last started. Never on a waiting
  // or blocked row; on a finished row only when it is a presumed end.
  const lastTool =
    kind === "progress" || (kind === "finished" && isPresumedEnded(row))
      ? lastToolLabel(row, now)
      : null;
  const background = kind === "waiting" || kind === "resuming" ? backgroundLabel(row) : null;
  return (
    <li className="kb-now__row" data-testid="now-row" data-live-state={row.state}>
      <span
        className="kb-now__row-harness"
        title={row.harness}
        aria-hidden="true"
      >
        {harnessGlyph(row.harness)}
      </span>
      <span className="kb-now__row-body">
        <span className="kb-now__row-line1">
          <span className="kb-now__row-time" title="time in this state">
            {elapsed}
          </span>
          <Link
            to={pageTo}
            state={{ from }}
            className="kb-now__row-project kb-now__row-link"
            data-testid="now-row-open"
          >
            {primary}
          </Link>
          {kind === "progress" && isStalled(row) && (
            <span
              className="kb-now__row-doubt"
              data-testid="now-row-stalled"
              title="the agent still holds the turn, but this is well past any plausible single tool call — silence is not evidence it's actually waiting on you"
            >
              stalled?
            </span>
          )}
          {kind === "waiting" && isLongWait(row) && (
            <span
              className="kb-now__row-doubt"
              data-testid="now-row-longwait"
              title="waiting more than a working day — still on your plate, just older"
            >
              long wait
            </span>
          )}
          {kind === "finished" && isPresumedEnded(row) && (
            <span
              className="kb-now__row-doubt"
              data-testid="now-row-presumed-ended"
              title="no SessionEnd signal fired — the lease simply expired with nothing landing since. An inference, not an observed end."
            >
              presumed ended
            </span>
          )}
          {lastTool && (
            <span
              className="kb-now__row-lasttool"
              data-testid="now-row-last-tool"
              title={LAST_TOOL_TITLE}
            >
              {lastTool}
            </span>
          )}
          {background && (
            <span
              className="kb-now__row-background"
              data-testid="now-row-background"
              title={BACKGROUND_TITLE}
            >
              {background}
            </span>
          )}
          {row.term && terminalAdmitted && !phone && (
            <Link
              to={`${pageTo}#sec-terminal`}
              state={{ from }}
              className="kb-now__row-term"
              data-testid="now-row-open-terminal"
            >
              Open terminal
            </Link>
          )}
          {honesty && (
            <span
              className="kb-now__row-honesty"
              data-testid="now-row-honesty"
              data-kb-live-honesty={honesty}
              title={liveHonestyTitle(honesty)}
            >
              {liveHonestyLabel(honesty)}
            </span>
          )}
          <SnoozeControl row={row} />
        </span>
        <SessionTakeLine take={takes?.get(row.session_id)} now={now} />
        {kind === "blocked" && (
          <span
            className="kb-now__row-blocked"
            data-testid="now-row-blocked-reason"
            title={row.detail_reason ?? undefined}
          >
            {blockedLabel(row)}
          </span>
        )}
        {secondary && (
          <span className="kb-now__row-line2" title={lastLine}>
            {secondary}
          </span>
        )}
      </span>
      {phone ? (
        <span className="kb-now__row-actions">
          {row.term && terminalAdmitted && (
            <IconLink
              to={`${pageTo}#sec-terminal`}
              state={{ from }}
              className="kb-now__row-cell kb-now__row-term"
              label="Open terminal"
              icon={<Icon.TerminalHub aria-hidden="true" />}
              testId="now-row-open-terminal"
            />
          )}
          <CopyResumeIcon resume={row.resume} />
        </span>
      ) : (
        <CopyResumeButton resume={row.resume} />
      )}
    </li>
  );
}

/// The row's ONE primary action (design §7): copy the exact, harness-correct
/// resume command the server already computed. Same inline copy-with-
/// timeout pattern `ResumeCommand`/`ResumeSection` use in sessions.tsx
/// (duplicated there twice already — a third small copy here follows that
/// established shape rather than inventing a shared abstraction for a few
/// lines).
function CopyResumeButton({ resume }: { resume: string }) {
  const [copied, setCopied] = useState(false);
  const copy = () => {
    void navigator.clipboard?.writeText(resume).then(
      () => {
        setCopied(true);
        setTimeout(() => setCopied(false), 1500);
      },
      () => {},
    );
  };
  return (
    <button
      type="button"
      className="kb-now__row-resume"
      onClick={copy}
      data-testid="now-row-resume-copy"
      title={resume}
    >
      {copied ? <Icon.Check aria-hidden /> : <Icon.Copy aria-hidden />}
      {copied ? "copied" : "resume"}
    </button>
  );
}

/// PH2-SES-A - the phone's copy action: an icon cell (44 px) with a stable name and a long-press label. The
/// confirmation is the glyph flipping to a check, as in the desktop button; the copied string is the row's own
/// precomputed `resume`, exactly as there.
function CopyResumeIcon({ resume }: { resume: string }) {
  const [copied, setCopied] = useState(false);
  const copy = () => {
    void navigator.clipboard?.writeText(resume).then(
      () => {
        setCopied(true);
        setTimeout(() => setCopied(false), 1500);
      },
      () => {},
    );
  };
  return (
    <IconBtn
      label={copied ? "copied" : "copy resume command"}
      titleText={resume}
      icon={copied ? <Icon.Check aria-hidden="true" /> : <Icon.Copy aria-hidden="true" />}
      className="kb-now__row-cell kb-now__row-resume"
      testId="now-row-resume-copy"
      onClick={copy}
    />
  );
}

/// True while `location.hash` names the anchor of one of `rows`. A user toggle still wins over it.
function useHashOwner(anchors: Map<string, string>, rows: readonly LiveStatusRow[]): boolean {
  const read = () => (typeof window === "undefined" ? "" : window.location.hash.replace(/^#/, ""));
  const [hash, setHash] = useState(read);
  useEffect(() => {
    const on = () => setHash(read());
    on();
    window.addEventListener("hashchange", on);
    return () => window.removeEventListener("hashchange", on);
  }, []);
  if (!hash) return false;
  return rows.some((r) => anchors.get(r.session_id) === hash);
}
