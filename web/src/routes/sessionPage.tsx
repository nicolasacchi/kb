// A4 — one session's page at `/sessions/:sid`, rendering A3's
// `kb-session-card/1`. Track A owns this page and the card; kb-term owns
// the panel (filled into `<TerminalSlot>` later). Every number comes from
// the card (surfaced, never scored); the SPA builds no command string and
// no transcript excerpt. One column at every width; sections are
// `<details>` — open on desktop (viewport wider than useIsMobile's 860px
// MOBILE_MAX_WIDTH), collapsed on mobile.

import { useEffect, useMemo, useState, type ReactNode } from "react";
import { Link, Navigate, useLocation, useParams } from "react-router-dom";
import { useInfiniteQuery } from "@tanstack/react-query";
import { StateCard } from "@kb/ui/StateCard";
import { Icon } from "@kb/ui/icons";
import { IconBtn } from "@kb/ui/IconBtn";
import { MoreSheet, type MoreRow } from "@kb/ui/MoreSheet";
import { STATE_MARK_LABELS, StateMark, type StateMarkState } from "@kb/ui/StateMark";
import { LoadingRows } from "@kb/ui/LoadingRows";
import { useIsMobile } from "../hooks/useIsMobile";
import { useNowTick } from "../hooks/useNowTick";
import { useSessionCard } from "../hooks/useSessionCard";
import { useSessionDetail } from "../hooks/useSessions";
import {
  fetchSessionChildren,
  type SessionCard,
  type LiveLane,
  type ChildRow,
  type ChildrenLane,
  type ChildrenResponse,
} from "../api/sessions";
import { TerminalSlot, shouldRenderTerminal } from "../components/TerminalSlot";
import { CodeLaneSection } from "../components/sessions/CodeLaneSection";
import { ChecksSection, CommitsSection, ResumeCommand } from "./sessions";
import { HandoffPanel } from "../components/HandoffPanel";
import { ControlBanner } from "../components/dispatch/ControlBanner";
import CommentBody from "../components/CommentBody";
import { SessionSnooze, useSnoozeMoreRows } from "../components/SnoozeControl";
import { ResumeInTerminal } from "../components/ResumeInTerminal";
import { sessionDisplayName } from "../lib/sessionDisplayName";
import {
  formatActiveDuration,
  harnessGlyph,
  substanceBadge,
} from "../lib/sessionChips";
import { SessionProse } from "../components/sessions/SessionProse";
import { apartHints } from "../lib/sessionApart";
import { replayUrl, turnOfHash } from "../lib/sessionsUrl";
import { artifactHref } from "../lib/artifactHref";
import { relativeAge } from "../lib/time";
import { unsavedNote } from "../lib/unsaved";
import { ImagesSection } from "../terminal/ImagesSection";
import { useSessionImageRefs } from "../terminal/sessionImages";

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

/// The state of the session, as a shape and its word (never the shape alone).
function StateChip({ live }: { live: LiveLane }) {
  const mark = pageMark(live);
  const own = live.available && !live.blocked ? live.state : undefined;
  // "cold" is a wait of more than a working day: the ball is still with the reader.
  const word = own === "cold" ? "waiting" : (own?.replace(/_/g, " ") ?? STATE_MARK_LABELS[mark]);
  return (
    <span className="kb-sp__chip" data-testid="session-live-state">
      <StateMark state={mark} decorative /> {word}
      {live.available && live.since_secs != null ? ` · ${formatActiveDuration(live.since_secs)} ago` : ""}
    </span>
  );
}


/// PH2-SES-A - the title bar's state mark, from the card's own live lane (the daemon derives the state; this
/// only picks a shape): blocked -> needs, working/stalled -> working, waiting/cold -> idle, anything else
/// (finished, presumed ended, no live row at all) -> ended.
export function pageMark(live: LiveLane): StateMarkState {
  if (live.available && live.state) {
    if (live.blocked) return "needs";
    if (live.state === "working" || live.state === "stalled") return "working";
    if (live.state === "waiting" || live.state === "cold") return "idle";
  }
  return "ended";
}

/// PH2-SES-A - the phone's one-row title bar: [back][title][state mark][copy resume][More]. Back keeps
/// `session-back`; the lineage, replay and transcript links live behind More (when the page has any).
function PhoneTitleBar({
  title,
  backTo,
  mark,
  resume,
  onMore,
}: {
  title: string;
  backTo: string;
  mark: StateMarkState;
  resume: string;
  onMore?: () => void;
}) {
  const [copied, setCopied] = useState(false);
  return (
    <div className="kb-sp__bar" data-testid="session-titlebar">
      <Link to={backTo} className="kb-sp__bar-btn" data-testid="session-back" aria-label="back" title="back">
        <Icon.ArrowLeft aria-hidden="true" />
      </Link>
      <h1 className="kb-sp__title kb-sp__bar-title" title={title}>{title}</h1>
      <StateMark state={mark} />
      <IconBtn
        label={copied ? "copied" : "copy resume command"}
        titleText={resume}
        icon={copied ? <Icon.Check aria-hidden="true" /> : <Icon.Copy aria-hidden="true" />}
        className="kb-sp__bar-btn"
        testId="session-copy-resume"
        onClick={() => {
          void navigator.clipboard?.writeText(resume).then(
            () => {
              setCopied(true);
              setTimeout(() => setCopied(false), 1500);
            },
            () => {},
          );
        }}
      />
      {onMore && (
        <IconBtn
          label="More"
          icon={<Icon.More aria-hidden="true" />}
          className="kb-sp__bar-btn"
          testId="session-more"
          aria-haspopup="dialog"
          onClick={onMore}
        />
      )}
    </div>
  );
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
/// capture yet (`card.capture_pending`). Header + live state, one caption
/// saying when the rest arrives, the Terminal section (the same `<details
/// id="sec-terminal">` as the full page, so `#sec-terminal` lands here too)
/// and the resume command. Every capture-backed section is omitted: they
/// would only say "no capture yet". Nothing here polls: the page leaves this
/// view by itself when the card query is invalidated (the bridge's
/// `session.captured` / `session.state` handlers) and answers a full card.
function LiveOnlyPage({
  sid,
  card,
  from,
  open,
  terminalOpen,
  phone,
}: {
  sid: string;
  card: SessionCard;
  from: string | undefined;
  phone: boolean;
  open: boolean;
  /// `open`, or forced open by a `#sec-terminal` landing.
  terminalOpen: boolean;
}) {
  const sum = card.summary;
  const live = card.live;
  return (
    <div className="kb-sp" data-testid="session-page">
      <header className="kb-sp__head">
        {phone ? (
          <PhoneTitleBar
            title={sum.display_name}
            backTo={from ?? `/sessions?focus=${encodeURIComponent(sid)}`}
            mark={pageMark(live)}
            resume={sum.resume}
          />
        ) : (
          <>
            <p className="kb-sp__back">
              <Link
                to={from ?? `/sessions?focus=${encodeURIComponent(sid)}`}
                data-testid="session-back"
              >
                <Icon.ArrowLeft aria-hidden="true" /> back
              </Link>
            </p>
            <h1 className="kb-sp__title">{sum.display_name}</h1>
          </>
        )}
        <p className="kb-sp__sub">
          <code>{sid}</code>
          {sum.project_slug ? ` · ${sum.project_slug}` : ""}
        </p>
        <p className="kb-sp__chips">
          <span className="kb-sp__chip">
            {harnessGlyph(sum.harness)} {sum.harness}
          </span>
          {live.available && live.state && <StateChip live={live} />}
        </p>
        <UnsavedLine live={live} />
        <p className="kb-sp__caption" data-testid="session-capture-pending">
          No transcript yet. This session was heard from live; its transcript,
          files, commits and the rest land at the end of its first turn, and
          this page fills in by itself.
        </p>
      </header>

      {/* DISP24: acts addressed to this session; no node while dispatch is off. */}
      <ControlBanner sid={sid} phone={phone} />
      <SessionSnooze sid={sid} />

      {shouldRenderTerminal(card.terminal) && (
        <details
          id="sec-terminal"
          data-testid="session-sec-terminal"
          open={terminalOpen}
          className="kb-sp__sec"
        >
          <summary className="kb-sp__sum">
            <h2>Terminal</h2>
          </summary>
          <div className="kb-sp__body">
            <TerminalSlot
              sid={sid}
              termId={card.terminal.term_id}
              harness={sum.harness}
              state={card.terminal.state}
              lane={card.terminal}
            />
          </div>
        </details>
      )}

      <Section name="resume" title="Resume" open={open}>
        <ResumeCommand sessionId={sid} resume={sum.resume} />
      </Section>
    </div>
  );
}

// DK-SESS-A - desktop only: the sections in a main column and the head bits in a side card. Below 1200px the
// CSS dissolves both wrappers (`display: contents`), so the old single column and its reading order come back;
// on a phone this renders no wrapper at all (the same children, in the same place, as before).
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

export default function SessionPage() {
  const { sid } = useParams<{ sid: string }>();
  const location = useLocation();
  const isMobile = useIsMobile();
  const now = useNowTick(30_000);
  // PH2-SES-A - the phone title bar's More sheet.
  const [moreOpen, setMoreOpen] = useState(false);
  const { card, loading, error, retry } = useSessionCard(sid ?? "");
  // SNOOZE: the phone page offers it from the More sheet (the header is a capped title bar).
  const snoozeRows = useSnoozeMoreRows(sid ?? "");
  // The outcome section reuses the inspector's ChecksSection, which needs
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
  // FUWEBOPEN — landing on `#sec-terminal` (the Now band's "Open terminal"
  // link) must open that section and scroll to it, also on mobile where
  // sections start collapsed.
  // The same for the other sections: the list's "+3 subagents" links to
  // `#sec-children`, and the browser's own jump runs before the card is here.
  const wanted = /^#sec-[a-z]+$/.test(location.hash) ? location.hash.slice(1) : null;
  const wantsTerminal = wanted === "sec-terminal";
  const wantedShown = !!card && (!wantsTerminal || shouldRenderTerminal(card.terminal));
  useEffect(() => {
    if (wanted === null || !wantedShown) return;
    document.getElementById(wanted)?.scrollIntoView?.({ block: "start" });
  }, [wanted, wantedShown]);

  if (!sid) {
    return (
      <StateCard
        kind="empty"
        title="No session selected"
        reason="Navigate to a session page first."
      />
    );
  }
  if (loading) {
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
          { label: "All sessions", href: "/sessions" },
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
        from={(location.state as { from?: string } | null)?.from}
        open={!isMobile}
        terminalOpen={!isMobile || wantsTerminal}
        phone={isMobile}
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
  const husk = substanceBadge(sum.substance);
  const treeTarget = sum.root_session_id ?? sum.parent_session_id;
  const from = (location.state as { from?: string } | null)?.from;
  const open = !isMobile;
  const notCommitted = card.outcome.not_committed;
  const notCommittedFiles = new Set(notCommitted?.files ?? []);
  const memoryById = new Map(memories.map((m) => [m.id, m] as const));
  const recalled = card.memory.available ? card.memory.recalled : [];
  const documents = card.files.available ? (card.files.documents ?? []) : [];
  const documentsTotal = Math.max(card.files.documents_total ?? 0, documents.length);
  // A section with nothing in it is not drawn: one line at the end of the page names them all. A lane that could
  // not be read keeps its section, because it has a reason to give.
  const has = {
    children: !card.children.available || card.children.total > 0,
    documents: documents.length > 0,
    files: !card.files.available || card.files.total > 0,
    decisions: !card.decisions.available || card.decisions.total > 0,
    commits: !card.commits.available || card.commits.commits.length > 0,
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
    has.slate ? null : "slate",
    has.comments ? null : "comments and readings",
    has.images || images.loading ? null : "images",
  ].filter((s) => s !== null);
  const transcriptHref =
    detail?.source_relative != null
      ? artifactHref(card.kb, detail.source_relative)
      : null;

  // An address that names a turn (a note saved from an answer has one) is for the transcript, where the turns are.
  const turn = turnOfHash(location.hash);
  if (turn !== null && detail?.source_relative != null) {
    return <Navigate to={artifactHref(card.kb, detail.source_relative, { turn })} replace />;
  }

  const leaf = (n: string) => "/sessions/" + encodeURIComponent(n);

  // PH2-SES-A - what the phone title bar's More sheet holds: lineage (root/parent, continued from/in), then the
  // replay and the transcript (the Transcript section is not drawn on a phone).
  const moreRows: MoreRow[] = [];
  if (treeTarget && treeTarget !== sid) {
    moreRows.push({
      icon: <Icon.Branch aria-hidden="true" />,
      label: sum.root_session_id ? "root session" : "parent session",
      href: leaf(treeTarget),
      testId: "session-tree-link",
    });
  }
  if (sum.continued_from) {
    moreRows.push({
      icon: <Icon.Branch aria-hidden="true" />,
      label: `continued from ${sum.continued_from.harness} session`,
      href: leaf(sum.continued_from.session_id),
      testId: "session-continued-from",
    });
  }
  for (const l of sum.continued_in ?? []) {
    moreRows.push({
      icon: <Icon.Branch aria-hidden="true" />,
      label: `continued in ${l.harness} session`,
      href: leaf(l.session_id),
      testId: "session-continued-in",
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

  // `MoreSheet` draws an `href` row through this: a router `Link` that keeps the row's testid (the sheet itself
  // only puts `testId` on button rows).
  const moreTestIds = new Map(moreRows.flatMap((r) => ("href" in r && r.href && r.testId ? [[r.href, r.testId] as const] : [])));
  const renderMoreLink = (href: string, children: ReactNode, className: string, onNavigate: () => void): ReactNode => (
    <Link to={href} className={className} data-testid={moreTestIds.get(href)} onClick={onNavigate}>
      {children}
    </Link>
  );

  // DK-SESS-A - the id line, the chips and the lead: on a phone they stay in the header (unchanged); from the
  // desktop branch they ride in the side card, which the CSS puts beside the sections at 1200px and up and back
  // in the old reading order below it.
  const headBits = (
    <>
      <p className="kb-sp__sub">
        <code>{sid}</code> · <span>{card.kb}</span>
        {sum.project_slug ? ` · ${sum.project_slug}` : ""}
      </p>
      <p className="kb-sp__chips">
        <span className="kb-sp__chip">
          {harnessGlyph(sum.harness)} {sum.harness}
        </span>
        {husk && <span className="kb-sp__chip">{husk}</span>}
        <span className="kb-sp__chip">
          active {formatActiveDuration(sum.active_secs)}
        </span>
        {/* An ended session says so once, with its date. */}
        {pageMark(card.live) !== "ended" && <StateChip live={card.live} />}
        <span className="kb-sp__chip">
          started {fmtDate(sum.started_at)} · {relativeAge(sum.started_at, now)} ago
        </span>
        {sum.ended_at > 0 && (
          <span className="kb-sp__chip">
            {pageMark(card.live) === "ended" ? (
              <>
                <StateMark state="ended" decorative /> ended
              </>
            ) : (
              "last saved"
            )}{" "}
            {fmtDate(sum.ended_at)} · {relativeAge(sum.ended_at, now)} ago
          </span>
        )}
      </p>
      <UnsavedLine live={card.live} />
      {/* Drawn beside the sections only (the CSS hides it below 1200px): above them it would push them down when it
          arrives. */}
      {!isMobile && showAsked && (
        <p className="kb-sp__asked" data-testid="session-page-asked" title={asked}>
          <span className="kb-sp__asked-label">Asked: </span>
          {asked}
        </p>
      )}
    </>
  );

  // Not `<main>`: the app shell already is the page's one main landmark.
  return (
    <div className="kb-sp" data-testid="session-page">
      <header className="kb-sp__head">
        {isMobile ? (
          <PhoneTitleBar
            title={title}
            backTo={from ?? `/sessions?focus=${encodeURIComponent(sid)}`}
            mark={pageMark(card.live)}
            resume={sum.resume}
            onMore={() => setMoreOpen(true)}
          />
        ) : (
          <>
        <p className="kb-sp__back">
          <Link
            to={from ?? `/sessions?focus=${encodeURIComponent(sid)}`}
            data-testid="session-back"
          >
            <Icon.ArrowLeft aria-hidden="true" /> back
          </Link>
          {treeTarget && treeTarget !== sid && (
            <>
              {" · "}
              <Link to={leaf(treeTarget)} data-testid="session-tree-link">
                {sum.root_session_id ? "root session" : "parent session"}
              </Link>
            </>
          )}
          {sum.continued_from && (
            <>
              {" · "}
              <Link to={leaf(sum.continued_from.session_id)} data-testid="session-continued-from">
                continued from {sum.continued_from.harness} session
              </Link>
            </>
          )}
          {sum.continued_in && sum.continued_in.length > 0 && (
            <span data-testid="session-continued-in">
              {" · continued in "}
              {sum.continued_in.map((l, i) => (
                <span key={`${l.session_id}:${i}`}>
                  {i > 0 && ", "}
                  <Link to={leaf(l.session_id)}>{l.harness} session</Link>
                </span>
              ))}
            </span>
          )}
        </p>
        <h1 className="kb-sp__title">{title}</h1>
          </>
        )}
        {isMobile && headBits}
      </header>

      {/* DISP24: acts addressed to this session; no node while dispatch is off. */}
      <ControlBanner sid={sid} phone={isMobile} />
      {!isMobile && <SessionSnooze sid={sid} />}

      {shouldRenderTerminal(card.terminal) && (
        <details
          id="sec-terminal"
          data-testid="session-sec-terminal"
          open={open || wantsTerminal}
          className="kb-sp__sec"
        >
          <summary className="kb-sp__sum">
            <h2>Terminal</h2>
          </summary>
          <div className="kb-sp__body">
            <TerminalSlot
              sid={sid}
              rootSid={sum.root_session_id}
              termId={card.terminal.term_id}
              harness={sum.harness}
              state={card.terminal.state}
              lane={card.terminal}
            />
          </div>
        </details>
      )}

      <SpCols desktop={!isMobile} side={headBits}>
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

      {/* Only corpus documents, each a link; Files below stays the plain list of paths. */}
      {has.documents && (
      <Section name="documents" title={`Documents · ${documentsTotal}`} open={open}>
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
        {documentsTotal > documents.length && (
          <p className="kb-sp__caption">showing {documents.length} of {documentsTotal}</p>
        )}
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
          <CommitsSection commits={card.commits.commits} loading={false} heading={false} />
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
      {/* FXA4 — the card's `research` and `live` lanes are fetched but
          intentionally not rendered as sections on A4: brief §3's section
          list omits them (the inspector already surfaces research via its
          own section, and live state is the /sessions Now band's job). No
          `sec-research`/`sec-live` testid exists by design; the page test
          pins the omission. Later units may add a seam here. */}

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
      <Section name="slate" title="Slate" open={open}>
        {!card.slate.available ? (
          <Unavailable reason={card.slate.reason} />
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

      <Section name="resume" title="Resume" open={open}>
        <ResumeCommand sessionId={sid} resume={sum.resume} />
        <HandoffPanel
          key={sid}
          sessionId={sid}
          harness={sum.harness}
          terminalAdmitted={card.terminal.admitted && card.terminal.reason !== "terminal disabled"}
          cwd={detail?.cwd}
        />
        <ResumeInTerminal
          key={`resume-term:${sid}`}
          sessionId={sid}
          hasLiveTerminal={card.terminal.available}
        />
      </Section>

      {/* Last on purpose: how many pictures there are is known only after a read of the whole transcript, and a
          section that appears or not at the end moves nothing. */}
      {has.images && <ImagesSection sid={sid} open={open} />}
      {nothing.length > 0 && (
        <p className="kb-sp__nothing" data-testid="session-nothing-recorded">
          Nothing recorded for: {nothing.join(", ")}.
        </p>
      )}
      </SpCols>
      {isMobile && (
        <MoreSheet
          open={moreOpen}
          onClose={() => setMoreOpen(false)}
          title="Session actions"
          renderLink={renderMoreLink}
          rows={moreRows}
        />
      )}
    </div>
  );
}
