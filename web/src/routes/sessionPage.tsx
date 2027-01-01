// A4 — one session's page at `/sessions/:sid`, rendering A3's
// `kb-session-card/1`. No terminal is drawn here: the page's one filled
// button opens it or goes on with the session (WAYS). Every number comes from
// the card (surfaced, never scored); the SPA builds no command string and
// no transcript excerpt. One column at every width; sections are
// `<details>` — open on desktop (viewport wider than useIsMobile's 860px
// MOBILE_MAX_WIDTH), collapsed on mobile.

import { Fragment, useEffect, useLayoutEffect, useMemo, useState, type ReactNode } from "react";
import { Link, Navigate, useLocation, useNavigate, useParams } from "react-router-dom";
import { useInfiniteQuery } from "@tanstack/react-query";
import { StateCard } from "@kb/ui/StateCard";
import { Icon } from "@kb/ui/icons";
import { IconBtn } from "@kb/ui/IconBtn";
import { Menu, type MenuItem } from "@kb/ui/Menu";
import { MoreSheet, type MoreRow } from "@kb/ui/MoreSheet";
import { StateMark, type StateMarkState } from "@kb/ui/StateMark";
import { LoadingRows } from "@kb/ui/LoadingRows";
import { useIsMobile } from "../hooks/useIsMobile";
import { useNowTick } from "../hooks/useNowTick";
import { useSessionCard } from "../hooks/useSessionCard";
import { useSessionDetail } from "../hooks/useSessions";
import { useSessionHead } from "../hooks/useSessionHead";
import {
  fetchSessionChildren,
  type SessionCard,
  type LiveLane,
  type ChildRow,
  type ChildrenLane,
  type ChildrenResponse,
} from "../api/sessions";
import { ContinueInTerminal, OpenTermsProvider, useContinueDoor, type DoorSession } from "../components/ContinueInTerminal";
import { CodeLaneSection } from "../components/sessions/CodeLaneSection";
import { ChecksSection } from "../components/sessions/ChecksSection";
import { CommitsSection } from "../components/sessions/CommitsSection";
import { ResearchSection } from "../components/sessions/ResearchSection";
import { HandoffDialog, handoffTargets } from "../components/HandoffPanel";
import { ControlBanner } from "../components/dispatch/ControlBanner";
import CommentBody from "../components/CommentBody";
import { RENAME_LABEL, RenameSession } from "../components/RenameSession";
import { SessionSnooze, useSnoozeMoreRows } from "../components/SnoozeControl";
import { useSessionGroup, useSessionPlace } from "../components/SessionGroup";
import { MoveHere } from "../components/MoveHere";
import { useIdentity } from "../hooks/useArtifactHost";
import { useGroups } from "../terminal/groups/useGroups";
import { sessionDisplayName } from "../lib/sessionDisplayName";
import { formatActiveDuration, harnessGlyph } from "../lib/sessionChips";
import { HelperSaid } from "../components/sessions/HelperSaid";
import { LeftInFolder } from "../components/sessions/LeftInFolder";
import { SessionProse } from "../components/sessions/SessionProse";
import { SimilarSection } from "../components/sessions/SimilarSection";
import { hasWays, WaysBlock, wayRows, type WaysOf } from "../components/sessions/WaysBlock";
import { apartHints } from "../lib/sessionApart";
import { helperOf, helperTurnUrl, replayUrl, sessionsUrl, turnOfHash } from "../lib/sessionsUrl";
import { artifactHref } from "../lib/artifactHref";
import { boardReason } from "../lib/boardWords";
import { saidAt, wayBack, type WayBack } from "../lib/foundPlace";
import { docKey, setLastResult } from "../lib/lastGalleryUrl";
import { sessionExportUrl, triggerDownload } from "../lib/download";
import { useDocsDoor } from "../lib/projectHere";
import { launchHarnessLabel } from "../lib/termLaunch";
import { relativeAge } from "../lib/time";
import { toast } from "../lib/toast";
import { unsavedNote } from "../lib/unsaved";
import { ImagesSection } from "../terminal/ImagesSection";
import { useSessionImageRefs } from "../terminal/sessionImages";
import { SECOND_COPY } from "../terminal/hub/elsewhere";
import { RUN_LABEL, runOfLive } from "../terminal/hub/runState";

function fmtDate(unixSeconds: number): string {
  if (!unixSeconds) return "";
  const d = new Date(unixSeconds * 1000);
  return d.toLocaleString(undefined, {
    month: "short",
    day: "numeric",
    hour: "2-digit",
    minute: "2-digit",
  });
}

function Section({
  name,
  title,
  open,
  children,
}: {
  name: string;
  title: string;
  open: boolean;
  children: ReactNode;
}) {
  return (
    <details
      id={`sec-${name}`}
      data-testid={`session-sec-${name}`}
      open={open}
      className="kb-sp__sec"
    >
      <summary className="kb-sp__sum">
        <h2>{title}</h2>
      </summary>
      <div className="kb-sp__body">{children}</div>
    </details>
  );
}

/// WAYS-SEEN - the sessions that belong with this one. Nothing where there are none.
function WaysSection({ of, open, now }: { of: WaysOf; open: boolean; now: number }) {
  if (!hasWays(of)) return null;
  return (
    <Section name="ways" title="Ways" open={open}>
      <WaysBlock of={of} nowMs={now} />
    </Section>
  );
}

/// WAYS - the session's state, in the words of the Terminals page (`runState.ts`): waiting and cold are "idle". A
/// session that finished, or that the daemon presumes ended, keeps its own word; one that is not live has ended.
/// `runs`: a program holds it all the same (the page says where), so a long silence is no end.
export function pageState(live: LiveLane, runs = false): { mark: StateMarkState; word: string } {
  const own = live.available ? live.state : undefined;
  if (runs && (own === undefined || own === "finished" || own === "presumed_ended")) return { mark: "idle", word: RUN_LABEL.idle };
  if (own === undefined) return { mark: "ended", word: "ended" };
  if (own === "finished" || own === "presumed_ended") return { mark: "ended", word: own.replace("_", " ") };
  const run = runOfLive({ state: own, blocked: live.blocked === true });
  return { mark: run, word: RUN_LABEL[run] };
}

function StateWord({ live, runs }: { live: LiveLane; runs: boolean }) {
  const { mark, word } = pageState(live, runs);
  return (
    <span data-testid="session-live-state">
      <StateMark state={mark} decorative /> {word}
      {live.since_secs != null ? ` · ${formatActiveDuration(live.since_secs)} ago` : ""}
    </span>
  );
}

/// WAYS - the one quiet line under the title: the state while the session lives, its project, its group, its tool, when it
/// started and ended. The terminal of a subagent is its parent's: that link stands here too.
function QuietLine({ card, now, runs, group }: { card: SessionCard; now: number; runs: boolean; group: ReactNode }) {
  const sum = card.summary;
  const { terminal, live } = card;
  const ended = pageState(live, runs).mark === "ended";
  const docs = useDocsDoor("session", card.session_id);
  const at = (secs: number) => ({ title: `${relativeAge(secs, now)} ago`, children: fmtDate(secs) });
  const inParent = terminal.available && terminal.admitted && terminal.via === "root";
  const facts: ReactNode[] = [
    // An ended session says so once, with its date.
    (!ended || (card.capture_pending && live.available)) && <StateWord live={live} runs={runs} />,
    sum.project_slug,
    group,
    <>
      <span aria-hidden="true">{harnessGlyph(sum.harness)} </span>
      {launchHarnessLabel(sum.harness)}
    </>,
    sum.started_at > 0 && (
      <>
        started <span {...at(sum.started_at)} />
      </>
    ),
    sum.ended_at > 0 && (
      <>
        {ended ? "ended" : "last saved"} <span {...at(sum.ended_at)} />
      </>
    ),
    inParent &&
      (sum.root_session_id ? (
        <Link to={`/sessions/${encodeURIComponent(sum.root_session_id)}`} data-testid="session-term-root-link">
          Terminal in parent session
        </Link>
      ) : (
        <span data-testid="session-term-root-link">Terminal in parent session</span>
      )),
    // Last, because its answer can come after the rest: nothing on the line moves.
    docs && (
      <Link to={docs.to} title={docs.title} data-testid="session-project-docs">
        {docs.text}
      </Link>
    ),
  ].filter(Boolean);
  return (
    <p className="kb-sp__sub" data-testid="session-facts">
      {facts.map((f, i) => (
        <Fragment key={i}>
          {i > 0 && " · "}
          {f}
        </Fragment>
      ))}
    </p>
  );
}

function copyText(text: string, what: string): void {
  const failed = () => toast.err(`could not copy the ${what}: the clipboard is not available`);
  const done = navigator.clipboard?.writeText(text);
  if (done) void done.then(() => toast.ok(`${what} copied`), failed);
  else failed();
}

/// WAYS - what every session offers behind "...": its resume command and its id. Neither is drawn on the page.
/// The command names its folder where the server could say it (`claude -r` works only from there).
function copyRows(sid: string, sum: SessionCard["summary"]): MoreRow[] {
  const resume = sum.resume_in_folder ?? sum.resume;
  const id: MoreRow = {
    icon: <Icon.Copy aria-hidden="true" />,
    label: "Copy session ID",
    testId: "session-copy-id",
    onSelect: () => copyText(sid, "session ID"),
  };
  if (!resume) return [id];
  return [
    {
      icon: <Icon.Copy aria-hidden="true" />,
      label: "Copy resume command",
      testId: "session-copy-resume",
      onSelect: () => copyText(resume, "resume command"),
    },
    id,
  ];
}

/// WAYS - the head of the page, the same before and after the first capture: back, the title, ONE filled button
/// that goes on with the session, and "..." for all the rest. On a phone the title bar is one row
/// ([back][title][state mark][More]) and the button fills the width below it.
function PageHead({
  card,
  sid,
  title,
  from,
  phone,
  now,
  rows: given,
  back,
  partOf,
}: {
  card: SessionCard;
  sid: string;
  /// The session this one is a later part of, when its own capture says so.
  partOf?: string;
  title: string;
  /// The page this one was opened from: the arrow leads there, else to the Worklog.
  from: WayBack | null;
  phone: boolean;
  now: number;
  /// The rows of "...".
  rows: MoreRow[];
  /// Desktop: what follows the back link on its line.
  back?: ReactNode;
}) {
  const navigate = useNavigate();
  const [moreOpen, setMoreOpen] = useState(false);
  const [renaming, setRenaming] = useState(false);
  const backTo: WayBack = from ?? { to: sessionsUrl() };
  // A part of a long session runs where the session does. The chain says so at once, but only while the first part has a
  // capture. A subagent runs in its parent's terminal, which the card names as well.
  const session: DoorSession = { session_id: sid, segment_of: partOf ?? card.summary.segment_chain[0] };
  const { terminal } = card;
  const known = terminal.available && terminal.admitted ? terminal.term_id : undefined;
  const door = useContinueDoor(session, known);
  // A subagent stands where its main session does, and is moved there, not here.
  const root = card.summary.root_session_id;
  const admitted = useIdentity()?.terminal_admitted === true;
  const group = useSessionGroup(root ?? sid, { title, project: card.summary.project_slug ?? "", movable: admitted && !root });
  const rename: MoreRow = {
    icon: <Icon.Pen aria-hidden="true" />,
    label: RENAME_LABEL,
    testId: "session-rename-open",
    onSelect: () => setRenaming(true),
  };
  const base = group.row === null ? [rename, ...given] : [rename, group.row, ...given];
  const dialogs = (
    <>
      {group.dialog}
      {renaming ? <RenameSession sid={sid} title={title} onClose={() => setRenaming(false)} /> : null}
    </>
  );
  // ELSEWHERE - a session that runs now is not gone on with here: a line says where it runs, and the second copy is
  // behind "...", with what it would mean.
  const busy = door?.kind === "busy" ? door : null;
  // `known` can be the terminal of its parent, which says nothing of a subagent.
  const runs = busy !== null || (door?.kind === "open" && known === undefined);
  const place = busy ? (
    <p className="kb-sp__busy" data-testid="running-elsewhere">
      {busy.where === "outside" ? "Running outside kb. Go on with it where it runs." : "Running inside one of your terminals."}
    </p>
  ) : (
    <ContinueInTerminal session={session} known={known} className="kb-sp__go" />
  );
  const go = (
    <MoveHere
      key={session.segment_of ?? sid}
      sid={session.segment_of ?? sid}
      harness={card.summary.harness ?? ""}
      outside={busy?.where === "outside"}
      open={door?.kind === "open"}
    >
      {place}
    </MoveHere>
  );
  const rows: MoreRow[] = busy?.to
    ? [
        {
          icon: <Icon.TerminalHub aria-hidden="true" />,
          label: "Go on here anyway",
          caption: SECOND_COPY,
          testId: "session-go-anyway",
          href: busy.to,
        },
        ...base,
      ]
    : base;
  const facts = (
    <>
      <QuietLine card={card} now={now} runs={runs} group={group.fact} />
      <UnsavedLine live={card.live} />
    </>
  );
  if (!phone) {
    return (
      <header className="kb-sp__head">
        <p className="kb-sp__back">
          <Link to={backTo.to} state={backTo.state} data-testid="session-back">
            <Icon.ArrowLeft aria-hidden="true" /> back
          </Link>
          {back}
        </p>
        <div className="kb-sp__top">
          <h1 className="kb-sp__title">{title}</h1>
          {go}
          <Menu
            align="end"
            trigger={{ label: "More", icon: <Icon.More aria-hidden="true" />, className: "kb-ibtn", testId: "session-more" }}
            items={menuItems(rows, navigate)}
          />
        </div>
        {facts}
        {dialogs}
      </header>
    );
  }
  // `MoreSheet` draws an `href` row through this: a router `Link` that keeps the row's testid (the sheet itself
  // only puts `testId` on button rows).
  const testIds = new Map(rows.flatMap((r) => ("href" in r && r.href && r.testId ? [[r.href, r.testId] as const] : [])));
  const renderLink = (href: string, children: ReactNode, className: string, onNavigate: () => void): ReactNode => (
    <Link to={href} className={className} data-testid={testIds.get(href)} onClick={onNavigate}>
      {children}
    </Link>
  );
  return (
    <header className="kb-sp__head">
      <div className="kb-sp__bar" data-testid="session-titlebar">
        <Link to={backTo.to} state={backTo.state} className="kb-sp__bar-btn" data-testid="session-back" aria-label="back" title="back">
          <Icon.ArrowLeft aria-hidden="true" />
        </Link>
        <h1 className="kb-sp__title kb-sp__bar-title" title={title}>{title}</h1>
        <StateMark state={pageState(card.live, runs).mark} />
        <IconBtn
          label="More"
          icon={<Icon.More aria-hidden="true" />}
          className="kb-sp__bar-btn"
          testId="session-more"
          aria-haspopup="dialog"
          onClick={() => setMoreOpen(true)}
        />
      </div>
      {go}
      {facts}
      <MoreSheet
        open={moreOpen}
        onClose={() => setMoreOpen(false)}
        title="Session actions"
        renderLink={renderLink}
        rows={rows}
      />
      {dialogs}
    </header>
  );
}

/// The sheet's rows as the items of the desktop menu. `data-testid` is the row's own.
function menuItems(rows: MoreRow[], navigate: (to: string) => void): MenuItem[] {
  return rows.flatMap((r, i) => {
    if (r.kind !== undefined && r.kind !== "action") return [];
    return [
      {
        id: r.testId ?? String(i),
        label: r.label,
        icon: r.icon,
        disabled: r.disabled,
        hint: r.caption,
        attrs: r.testId ? { "data-testid": r.testId } : undefined,
        onSelect: () => {
          r.onSelect?.();
          if (r.href !== undefined) navigate(r.href);
        },
      },
    ];
  });
}

function Unavailable({ reason }: { reason?: string }) {
  return (
    <p className="kb-sp__empty">
      unavailable{reason ? ` — ${reason}` : ""}
    </p>
  );
}

export function ChildrenSection({
  sid,
  lane,
  open,
}: {
  sid: string;
  lane: ChildrenLane;
  open: boolean;
}) {
  const firstPage: ChildrenResponse = useMemo(
    () => ({
      session_id: sid,
      total: lane.total,
      items: lane.items,
      next_after: lane.next_after ?? null,
    }),
    [sid, lane],
  );
  // FXA4 — the key carries a lane generation (total + next cursor + first
  // row id) so a bridge-invalidated card with a NEW lane resets the paged
  // query instead of keeping stale pageParams and skipping/duplicating
  // children on the next "load more".
  const generation = `${lane.total}:${lane.next_after ?? ""}:${lane.items[0]?.session_id ?? ""}`;
  const q = useInfiniteQuery({
    queryKey: ["sessions", "card", sid, "children", generation] as const,
    enabled: lane.available,
    initialPageParam: null as string | null,
    queryFn: ({ pageParam, signal }): Promise<ChildrenResponse> =>
      pageParam === null
        ? Promise.resolve(firstPage)
        : fetchSessionChildren(sid, { after: pageParam, limit: 50 }, signal),
    getNextPageParam: (last: ChildrenResponse): string | undefined =>
      last.next_after ?? undefined,
  });
  const items: ChildRow[] = useMemo(
    () => (q.data?.pages ?? []).flatMap((p) => p.items),
    [q.data],
  );
  // Subagents of one session are often started with the same first words.
  const apart = useMemo(
    () => apartHints(items.map((c) => ({ id: c.session_id, name: c.display_name || c.session_id }))),
    [items],
  );

  return (
    <Section name="children" title={`Subagents · ${lane.total}`} open={open}>
      {!lane.available ? (
        <Unavailable reason={lane.reason} />
      ) : (
        <>
          <p className="kb-sp__total" data-testid="session-children-total">
            {lane.total} total
          </p>
          <ul className="kb-sp__list">
            {items.map((c, i) => (
              <li key={c.session_id} data-testid="session-child-row">
                <Link
                  to={`/sessions/${encodeURIComponent(c.session_id)}`}
                  data-testid="session-child-link"
                >
                  {apart[i] && <strong>{apart[i]} </strong>}
                  {c.display_name || c.session_id}
                </Link>
                <span className="kb-sp__meta">
                  {harnessGlyph(c.harness)} {c.harness} ·{" "}
                  {fmtDate(c.started_at)} · {c.files_edited_count} edited ·{" "}
                  {c.tool_calls} tools
                </span>
              </li>
            ))}
          </ul>
          {q.error && (
            <>
              <p
                className="kb-sp__caption"
                data-testid="session-children-error"
                role="alert"
              >
                {q.error instanceof Error ? q.error.message : "could not load more children"}
              </p>
              <button
                type="button"
                className="kb-sp__more"
                data-testid="session-children-retry"
                onClick={() => void q.refetch()}
              >
                retry
              </button>
            </>
          )}
          {q.hasNextPage && (
            <button
              type="button"
              className="kb-sp__more"
              data-testid="session-children-more"
              onClick={() => void q.fetchNextPage()}
              disabled={q.isFetchingNextPage}
            >
              {q.isFetchingNextPage ? "loading…" : "load more"}
            </button>
          )}
        </>
      )}
    </Section>
  );
}

/// The agent no longer saves this session to its own file: since when, and
/// whether kb has a copy. Nothing while it does.
function UnsavedLine({ live }: { live: LiveLane }) {
  const note = unsavedNote(live.available ? live.save : null);
  return note ? (
    <p className="kb-sp__caption" data-testid="session-unsaved">
      {note.text}
    </p>
  ) : null;
}

/// FUWEBOPEN — the page of a session the live registry knows but that has no
/// capture yet (`card.capture_pending`). The head of every session page and one
/// caption saying when the rest arrives. Every capture-backed section is omitted:
/// they would only say "no capture yet". Nothing here polls: the page leaves this
/// view by itself when the card query is invalidated (the bridge's
/// `session.captured` / `session.state` handlers) and answers a full card.
function LiveOnlyPage({
  sid,
  card,
  from,
  phone,
  now,
}: {
  sid: string;
  card: SessionCard;
  from: WayBack | null;
  phone: boolean;
  now: number;
}) {
  return (
    <div className="kb-sp" data-testid="session-page">
      <PageHead
        card={card}
        sid={sid}
        title={card.summary.display_name}
        from={from}
        phone={phone}
        now={now}
        rows={copyRows(sid, card.summary)}
      />
      <p className="kb-sp__caption" data-testid="session-capture-pending">
        No transcript yet. This session was heard from live; its transcript,
        files, commits and the rest land at the end of its first turn, and
        this page fills in by itself.
      </p>

      {/* DISP24: acts addressed to this session; no node while dispatch is off. */}
      <ControlBanner sid={sid} phone={phone} />
      <SessionSnooze sid={sid} />
      <WaysSection of={card.summary} open={!phone} now={now} />
    </div>
  );
}

// DK-SESS-A - desktop only: the sections in a main column and the request the session started from in a side card.
// Below 1200px the CSS dissolves the main wrapper (`display: contents`) and hides the card; on a phone this renders no
// wrapper at all.
function SpCols({ desktop, side, children }: { desktop: boolean; side: ReactNode; children: ReactNode }) {
  if (!desktop) return <>{children}</>;
  return (
    <div className="kb-sp__cols">
      <div className="kb-sp__main">{children}</div>
      <div className="kb-sp__side" data-testid="session-side-card">
        {side}
      </div>
    </div>
  );
}

/// The transcript at one turn, in the place of this page. It keeps the way back to the results the turn was found in.
function ToTurn({ href, doc, state }: { href: string; doc: string; state: unknown }) {
  // Before the navigation, which is an effect of the child: the reader asks for it as soon as it is drawn.
  useLayoutEffect(() => setLastResult(doc, wayBack(state)), [doc, state]);
  return <Navigate to={href} replace state={state} />;
}

export default function SessionPage() {
  return (
    <OpenTermsProvider>
      <Page />
    </OpenTermsProvider>
  );
}

function Page() {
  const { sid } = useParams<{ sid: string }>();
  const location = useLocation();
  const isMobile = useIsMobile();
  const now = useNowTick(30_000);
  // The session whose "Continue in ..." window is open: going to another session closes it.
  const [handoffFor, setHandoffFor] = useState<string | null>(null);
  const { card, loading, error, retry } = useSessionCard(sid ?? "");
  // Asked for together with the card: the head draws the group, and it must not come after the rest of the line.
  useGroups();
  useSessionPlace(sid ?? "");
  // SNOOZE: the phone page offers it from the More sheet only (the header is a capped title bar).
  const snoozeRows = useSnoozeMoreRows(sid ?? "");
  // The outcome section shows ChecksSection, which needs
  // the row+detail pair — the card summary is not a SessionRow, so the
  // page fetches the existing detail hook for it.
  // A live-only card (FUWEBOPEN) has no capture, so the detail bundle would
  // only 404: once the card says so, hold the query off until the first
  // capture lands (the bridge's session.captured handler then invalidates
  // both keys). Not gated on the card's arrival, so the common page keeps
  // fetching card and detail in parallel.
  const { detail, memories, loading: detailLoading } = useSessionDetail(
    card?.capture_pending ? null : (sid ?? null),
  );
  // The Images section reads the same cached references. On a phone they are read when the section is opened.
  const images = useSessionImageRefs(sid ?? "", !isMobile && !!card && !card.capture_pending);
  // The section, once drawn for a session, stays: it reads the references again when it appears after a failed read, and
  // leaving the page during that read would draw it anew at each failure, without end.
  const [imagesShownFor, setImagesShownFor] = useState<string | null>(null);
  if ((images.error !== null || images.refs.length > 0) && imagesShownFor !== sid) setImagesShownFor(sid ?? null);
  // A link can name a section: the list's "+3 subagents" links to
  // `#sec-children`, and the browser's own jump runs before the card is here.
  const wanted = /^#sec-[a-z]+$/.test(location.hash) ? location.hash.slice(1) : null;
  // An old link to `#sec-terminal` finds no such section and opens the page at its head, where the terminal's link is.
  const here = !!card;
  // An address that names a turn (a line that was found, a note saved from an answer) is for the transcript, where the
  // turns are. A helper's turn is in no transcript: this page shows it.
  const turn = turnOfHash(location.hash);
  const agent = helperOf(location.search);
  const from = wayBack(location.state);
  // Where the transcript is: one read, and not the nine others of the detail.
  const toTurn = turn !== null && agent === null && !card?.capture_pending;
  const head = useSessionHead(toTurn ? (sid ?? null) : null);
  const transcript = detail ?? head.detail;
  useEffect(() => {
    if (wanted === null || !here) return;
    document.getElementById(wanted)?.scrollIntoView?.({ block: "start" });
  }, [wanted, here]);

  if (!sid) {
    return (
      <StateCard
        kind="empty"
        title="No session selected"
        reason="Navigate to a session page first."
      />
    );
  }
  // On the way to a turn this page is not drawn: it would be gone again a moment later.
  if (loading || (card && toTurn && transcript === null && (head.loading || detailLoading))) {
    return (
      <div className="kb-sp" data-testid="session-page-loading">
        <LoadingRows rows={8} rowHeight="var(--row-h, 44px)" label="Loading session" />
      </div>
    );
  }
  // A failed re-read of a card that is already here keeps the page.
  if (!card) {
    return (
      <StateCard
        kind="degraded"
        title="Could not load session"
        reason={error ?? `session ${sid} not found`}
        actions={[
          { label: "Try again", onClick: retry, key: "session-retry" },
          { label: "Worklog", href: sessionsUrl() },
        ]}
        renderLink={(href, children) => <Link to={href}>{children}</Link>}
      />
    );
  }

  if (card.capture_pending) {
    return (
      <LiveOnlyPage
        sid={sid}
        card={card}
        from={from}
        phone={isMobile}
        now={now}
      />
    );
  }

  const sum = card.summary;
  const title = detail ? sessionDisplayName(detail) : sum.display_name;
  const outcomeText = card.outcome.last_assistant_text ?? "";
  // The request the session started from. Left out when the title already is that request.
  const asked = detail?.first_user_prompt?.replace(/\s+/g, " ").trim() ?? "";
  const titleStart = title.replace(/\s+/g, " ").replace(/…$/, "").trim();
  const showAsked = asked !== "" && !asked.startsWith(titleStart);
  const treeTarget = sum.root_session_id ?? sum.parent_session_id;
  const open = !isMobile;
  const notCommitted = card.outcome.not_committed;
  const notCommittedFiles = new Set(notCommitted?.files ?? []);
  const memoryById = new Map(memories.map((m) => [m.id, m] as const));
  const recalled = card.memory.available ? card.memory.recalled : [];
  const documents = card.files.available ? (card.files.documents ?? []) : [];
  const documentsTotal = Math.max(card.files.documents_total ?? 0, documents.length);
  const left = card.files.available ? (card.files.left ?? []) : [];
  // A section with nothing in it is not drawn: one line at the end of the page names them all. A lane that could
  // not be read keeps its section, because it has a reason to give.
  const has = {
    children: !card.children.available || card.children.total > 0,
    documents: documents.length > 0 || left.length > 0,
    files: !card.files.available || card.files.total > 0,
    decisions: !card.decisions.available || card.decisions.total > 0,
    commits: !card.commits.available || card.commits.commits.length > 0,
    research: !card.research.available || card.research.items.length > 0,
    memory: !card.memory.available || card.memory.produced_total > 0 || recalled.length > 0,
    slate: !card.slate.available || card.slate.slug != null,
    comments:
      !card.comments.available ||
      card.comments.open_count > 0 ||
      card.comments.raised_count > 0 ||
      card.comments.caption != null ||
      !card.readings.available ||
      card.readings.total > 0,
    images: isMobile || imagesShownFor === sid,
  };
  const nothing = [
    has.children ? null : "subagents",
    has.files ? null : "files",
    has.decisions ? null : "decisions",
    has.commits ? null : "commits",
    has.memory ? null : "memories",
    has.slate ? null : "board",
    has.comments ? null : "comments and readings",
    has.images || images.loading ? null : "images",
  ].filter((s) => s !== null);
  const transcriptHref =
    detail?.source_relative != null
      ? artifactHref(card.kb, detail.source_relative)
      : null;

  if (toTurn && transcript?.source_relative != null) {
    return (
      <ToTurn
        href={artifactHref(card.kb, transcript.source_relative, { turn })}
        doc={docKey(card.kb, transcript.artifact_id)}
        state={location.state}
      />
    );
  }

  const leaf = (n: string) => "/sessions/" + encodeURIComponent(n);

  // What "..." holds: the other ways to go on, then the root or parent session, on a phone the sessions that belong with it, the replay and the
  // transcript, which a phone draws nowhere else.
  const other = handoffTargets(sum.harness)[0];
  const moreRows: MoreRow[] = [];
  if (other) {
    moreRows.push({
      icon: <Icon.Terminal aria-hidden="true" />,
      label: other.label,
      testId: "session-continue-in-other",
      onSelect: () => setHandoffFor(sid),
    });
  }
  moreRows.push(...copyRows(sid, sum));
  moreRows.push({
    icon: <Icon.Download aria-hidden="true" />,
    label: "Download to resume elsewhere",
    caption: "Open it on another computer with kb sessions rehydrate.",
    testId: "session-download-bundle",
    onSelect: () => triggerDownload(sessionExportUrl(sid)),
  });
  if (treeTarget && treeTarget !== sid) {
    moreRows.push({
      icon: <Icon.Branch aria-hidden="true" />,
      label: sum.root_session_id ? "root session" : "parent session",
      href: leaf(treeTarget),
      testId: "session-tree-link",
    });
  }
  // On a phone the block of the page is far down: its sessions are here too.
  for (const row of isMobile ? wayRows(sum) : []) {
    moreRows.push({
      icon: <Icon.Branch aria-hidden="true" />,
      label: row.label,
      caption: row.caption,
      href: row.href,
      testId: "session-way",
    });
  }
  moreRows.push({
    icon: <Icon.Play aria-hidden="true" />,
    label: "replay this session",
    href: replayUrl(card.kb, sid),
    testId: "session-transcript-replay",
  });
  moreRows.push(
    transcriptHref
      ? {
          icon: <Icon.OpenInReader aria-hidden="true" />,
          label: "open transcript",
          href: transcriptHref,
          testId: "session-transcript-reader",
        }
      : {
          icon: <Icon.OpenInReader aria-hidden="true" />,
          label: detailLoading ? "transcript loading…" : "transcript unavailable",
          disabled: true,
          testId: "session-transcript-unavailable",
        },
  );

  moreRows.push(...snoozeRows);

  // Drawn beside the sections only (the CSS hides it below 1200px): above them it would push them down when it
  // arrives.
  const side = showAsked && (
    <p className="kb-sp__asked" data-testid="session-page-asked" title={asked}>
      <span className="kb-sp__asked-label">Asked: </span>
      {asked}
    </p>
  );
  const lineage = (
    <>
      {treeTarget && treeTarget !== sid && (
        <>
          {" · "}
          <Link to={leaf(treeTarget)} data-testid="session-tree-link">
            {sum.root_session_id ? "root session" : "parent session"}
          </Link>
        </>
      )}
    </>
  );

  // Not `<main>`: the app shell already is the page's one main landmark.
  return (
    <div className="kb-sp" data-testid="session-page">
      <PageHead
        card={card}
        sid={sid}
        title={title}
        from={from}
        phone={isMobile}
        now={now}
        rows={moreRows}
        back={lineage}
        partOf={detail?.segment_of}
      />

      {agent !== null ? (
        <HelperSaid
          key={`${sid} ${agent} ${turn}`}
          sid={sid}
          agent={agent}
          turn={turn}
          said={saidAt(helperTurnUrl(sid, agent, turn))}
          phone={isMobile}
        />
      ) : turn !== null ? (
        <p className="kb-sp__caption" role="status" data-testid="session-turn-missing">
          The message could not be opened: the transcript of this conversation could not be read.
        </p>
      ) : null}

      {/* DISP24: acts addressed to this session; no node while dispatch is off. */}
      <ControlBanner sid={sid} phone={isMobile} />
      {!isMobile && <SessionSnooze sid={sid} />}

      <SpCols desktop={!isMobile} side={side}>
      {/* PH2-SES-A - the outcome is the point of the page: open by default on a phone too. */}
      <Section name="outcome" title="Outcome" open>
        {!card.outcome.available ? (
          <Unavailable reason={card.outcome.reason} />
        ) : (
          <>
            {outcomeText && (
              <SessionProse
                text={outcomeText}
                className="kb-sp__outcome-text"
                kb={card.kb}
                fullHref={
                  detail?.source_relative != null
                    ? artifactHref(card.kb, detail.source_relative, { turn: "end" })
                    : null
                }
                testId="session-page-outcome-text"
              />
            )}
            {/* What the card already knows comes first; the checks arrive with the second read, in kept room. */}
            {notCommitted &&
              (notCommitted.files.length > 0 || notCommitted.caption) && (
              <div className="kb-sp__notcommitted" data-testid="session-page-notcommitted">
                {/* Folded: the Files section marks the same files one by one. */}
                {notCommitted.files.length > 0 && (
                  <details className="kb-sp__files-fold">
                    <summary>
                      {notCommitted.files.length === 1
                        ? "1 edited file is not in a commit"
                        : `${notCommitted.files.length} edited files are not in a commit`}
                    </summary>
                    <ul className="kb-sp__list">
                      {notCommitted.files.map((f) => (
                        <li key={f}>
                          <code>{f}</code>
                        </li>
                      ))}
                    </ul>
                  </details>
                )}
                {notCommitted.caption && (
                  <p className="kb-sp__caption" data-testid="session-page-notcommitted-caption">
                    {notCommitted.caption}
                  </p>
                )}
              </div>
            )}
            {detail ? (
              <ChecksSection row={detail} detail={detail} />
            ) : (
              detailLoading && <LoadingRows rows={4} rowHeight="var(--row-h, 44px)" label="Loading the checks" />
            )}
          </>
        )}
      </Section>

      <WaysSection of={sum} open={open} now={now} />

      {!isMobile && (
      <Section name="transcript" title="Transcript" open={open}>
        <p className="kb-sp__links">
          <Link to={replayUrl(card.kb, sid)} data-testid="session-transcript-replay">
            replay this session <Icon.Arrow aria-hidden="true" />
          </Link>
          {transcriptHref && (
            <>
              {" · "}
              <Link to={transcriptHref} data-testid="session-transcript-reader">
                open transcript <Icon.Arrow aria-hidden="true" />
              </Link>
            </>
          )}
          {!transcriptHref && (
            <>
              {" · "}
              <span
                className="kb-sp__meta"
                data-testid="session-transcript-unavailable"
              >
                {detailLoading
                  ? "transcript loading…"
                  : "transcript unavailable"}
              </span>
            </>
          )}
        </p>
      </Section>
      )}

      {has.children && (
        <ChildrenSection sid={sid} lane={card.children} open={open || wanted === "sec-children"} />
      )}

      {/* Corpus documents, each a link, then what the session left outside kb; Files below stays the plain list of
          paths. */}
      {has.documents && (
      <Section name="documents" title={documentsTotal > 0 ? `Documents · ${documentsTotal}` : "Documents"} open={open}>
        {documents.length > 0 && (
        <ul className="kb-sp__list kb-sp__docs">
          {documents.map((d) => (
            <li key={`${d.kb}:${d.source_relative}`}>
              <Link to={artifactHref(d.kb, d.source_relative)}>{d.title || d.source_relative}</Link>
              <span className="kb-sp__meta">
                {" "}
                {d.action === "write" ? "written" : "edited"} · {d.kb}
              </span>
            </li>
          ))}
        </ul>
        )}
        {documentsTotal > documents.length && (
          <p className="kb-sp__caption">showing {documents.length} of {documentsTotal}</p>
        )}
        <LeftInFolder sid={sid} items={left} total={Math.max(card.files.left_total ?? 0, left.length)} />
      </Section>
      )}

      {has.files && (
      <Section name="files" title={`Files · ${card.files.available ? card.files.total : 0}`} open={open}>
        {!card.files.available ? (
          <Unavailable reason={card.files.reason} />
        ) : (
          <>
            <p className="kb-sp__total" data-testid="session-files-total">
              {card.files.total} files · {card.files.read} read ·{" "}
              {card.files.edited} edited · {card.files.wrote} wrote
            </p>
            <ul className="kb-sp__list">
              {card.files.files.map((f) => (
                <li key={f.path}>
                  <code>{f.path}</code>
                  <span className="kb-sp__meta"> {f.action}</span>
                  {f.via_subagent && (
                    <span className="kb-sp__meta"> via subagent</span>
                  )}
                  {notCommittedFiles.has(f.path) && (
                    <span
                      className="kb-sp__marker"
                      data-testid="session-files-notcommitted"
                    >
                      {" "}
                      (not committed)
                    </span>
                  )}
                </li>
              ))}
            </ul>
          </>
        )}
      </Section>
      )}

      {has.decisions && (
      <Section
        name="decisions"
        title={`Decisions · ${card.decisions.available ? card.decisions.total : 0}`}
        open={open}
      >
        {!card.decisions.available ? (
          <Unavailable reason={card.decisions.reason} />
        ) : (
          <>
            {card.decisions.decisions.map((d, i) => (
              <div key={i} className="kb-sp__entry">
                <p className="kb-sp__entry-kind">{d.kind.replace(/_/g, " ")}</p>
                <p>{d.prompt}</p>
                {d.answer && <p>{d.answer}</p>}
              </div>
            ))}
          </>
        )}
      </Section>
      )}

      {has.commits && (
      <Section
        name="commits"
        title={`Commits · ${card.commits.available ? card.commits.total : 0}`}
        open={open}
      >
        {!card.commits.available ? (
          <Unavailable reason={card.commits.reason} />
        ) : (
          <CommitsSection commits={card.commits.commits} />
        )}
      </Section>
      )}

      {/* A5 — the code-side lane (`kbc-session-card/1`), fetched
          cross-origin through the doclens client. Renders nothing when
          the corpus has no code_url. For a subagent child the ROOT sid is
          passed (kb-code does no root resolution and trailer attribution
          stamps the MAIN sid); a root row has root_session_id null and
          falls back to its own sid. Deliberately NOT the parent fallback
          `treeTarget` uses above. */}
      <CodeLaneSection sid={sum.root_session_id ?? sid} kb={card.kb} />
      {/* Closed on a computer too: it says how the session went about it, not what came of it. The `live` lane has
          no section: the head says the state. */}
      {has.research && (
        <Section
          name="research"
          title={`Research · ${card.research.available ? card.research.total : 0}`}
          open={wanted === "sec-research"}
        >
          {!card.research.available ? (
            <Unavailable reason={card.research.reason} />
          ) : (
            <ResearchSection items={card.research.items} total={card.research.total} />
          )}
        </Section>
      )}

      {card.capture_pending ? null : (
        <SimilarSection
          sid={sid}
          prompt={detail ? (detail.first_user_prompt?.trim() ?? "") : detailLoading ? null : ""}
          project={detail?.project ?? detail?.project_key ?? undefined}
          wanted={wanted === "sec-similar"}
        />
      )}

      {has.memory && (
      <Section name="memory" title="Memory" open={open}>
        {!card.memory.available ? (
          <Unavailable reason={card.memory.reason} />
        ) : (
          <>
            {card.memory.produced_total > 0 && (
              <p className="kb-sp__total" data-testid="session-memory-produced-total">
                {card.memory.produced_total} produced
              </p>
            )}
            <ul className="kb-sp__list">
              {card.memory.produced.map((id) => {
                const m = memoryById.get(id);
                return (
                  <li key={id}>
                    {m ? <Link to={artifactHref(m.kb, m.source_relative)}>{m.title || id}</Link> : <code>{id}</code>}
                  </li>
                );
              })}
            </ul>
            {card.memory.recalled.length > 0 && (
              <p className="kb-sp__total" data-testid="session-memory-recalled-total">
                {card.memory.recalled.length} recalled
              </p>
            )}
            <ul className="kb-sp__list">
              {card.memory.recalled.map((r, i) => (
                <li key={`${r.kb}:${r.id}:${i}`}>
                  {r.source_relative ? (
                    <Link
                      to={artifactHref(r.kb, r.source_relative)}
                      data-testid="session-memory-recalled-link"
                    >
                      {r.title || r.id}
                    </Link>
                  ) : (
                    <span>{r.title || r.id}</span>
                  )}
                  <span className="kb-sp__meta"> {r.kb}</span>
                  {r.pos != null && (
                    <span className="kb-sp__meta" data-testid="session-memory-pos">
                      {" "}
                      pos {r.pos}
                    </span>
                  )}
                </li>
              ))}
            </ul>
          </>
        )}
      </Section>
      )}

      {has.slate && (
      <Section name="slate" title="Board" open={open}>
        {!card.slate.available ? (
          <Unavailable reason={boardReason(card.slate.reason)} />
        ) : (
          <>
            <p>
              <Link
                to={`/slates/${encodeURIComponent(card.slate.slug ?? "")}`}
                data-testid="session-slate-link"
              >
                {card.slate.slug}
              </Link>
              {card.slate.head_seq != null && (
                <span className="kb-sp__meta"> · seq {card.slate.head_seq}</span>
              )}
            </p>
            <p className="kb-sp__total">{card.slate.total} posts</p>
            <ul className="kb-sp__list">
              {card.slate.posts.map((p) => (
                <li key={`${p.seq}:${p.id}`}>
                  <span className="kb-sp__entry-kind">{p.kind}</span> {p.line}
                </li>
              ))}
            </ul>
          </>
        )}
      </Section>
      )}

      {has.comments && (
      <Section name="comments" title="Comments" open={open}>
        {!card.comments.available ? (
          <Unavailable reason={card.comments.reason} />
        ) : card.comments.open_count === 0 && card.comments.raised_count === 0 && !card.comments.caption ? null : (
          <>
            <p className="kb-sp__total">
              {card.comments.open_count} open · {card.comments.raised_count} raised
            </p>
            {card.comments.caption && <p className="kb-sp__caption">{card.comments.caption}</p>}
            <ul className="kb-sp__list">
              {[...card.comments.open, ...card.comments.raised].map((c) => (
                <li key={c.comment_id}>
                  <span className="kb-sp__entry-kind">{c.author}</span>{" "}
                  {c.file_label && (
                    <span className="kb-sp__meta">{c.file_label}</span>
                  )}
                  <CommentBody body={c.body} className="kb-sp__comment" kb={c.kb} id={c.artifact_id} />
                </li>
              ))}
            </ul>
          </>
        )}
        {!card.readings.available ? (
          <Unavailable reason={card.readings.reason} />
        ) : card.readings.total === 0 ? null : (
          <>
            <p className="kb-sp__total">{card.readings.total} readings</p>
            <ul className="kb-sp__list">
              {card.readings.items.map((r) => (
                <li key={`${r.kb}:${r.artifact_id}`}>
                  {r.source_relative ? (
                    <Link to={artifactHref(r.kb, r.source_relative)}>
                      {r.title || r.artifact_id}
                    </Link>
                  ) : (
                    <code>{r.artifact_id}</code>
                  )}
                  {r.read_pct != null && (
                    <span className="kb-sp__meta"> {r.read_pct}%</span>
                  )}
                </li>
              ))}
            </ul>
          </>
        )}
      </Section>
      )}

      {sum.segment_chain.length >= 2 && (
        <Section name="segments" title="Segments" open={open}>
          <p className="kb-sp__chain">
            {sum.segment_chain.map((id, i) => (
              <span key={`${id}:${i}`}>
                {i > 0 && <Icon.Arrow aria-hidden="true" />}
                <Link to={leaf(id)} title={id} aria-current={id === sid ? "page" : undefined}>
                  part {i + 1}
                </Link>
              </span>
            ))}
          </p>
        </Section>
      )}

      {/* Last on purpose: how many pictures there are is known only after a read of the whole transcript, and a
          section that appears or not at the end moves nothing. */}
      {has.images && <ImagesSection sid={sid} open={open} />}
      {nothing.length > 0 && (
        <p className="kb-sp__nothing" data-testid="session-nothing-recorded">
          Nothing recorded for: {nothing.join(", ")}.
        </p>
      )}
      </SpCols>
      {handoffFor === sid && (
        <HandoffDialog
          sessionId={sid}
          harness={sum.harness}
          terminalAdmitted={card.terminal.admitted && card.terminal.reason !== "terminal disabled"}
          cwd={detail?.cwd}
          onClose={() => setHandoffFor(null)}
        />
      )}
    </div>
  );
}
