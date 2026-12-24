import { useEffect, useMemo, useRef, type ReactNode } from "react";
import { WorklogTabs } from "../components/nav/SectionTabs";
import { Link, useLocation, useNavigate, useSearchParams } from "react-router-dom";
import { useScrollRestoration } from "../hooks/useScrollRestoration";
import { useQuery } from "@tanstack/react-query";
import {
  useSessionPresence,
  useSessions,
  useSessionDetail,
  useSessionFolders,
  useSessionProjects,
  useSessionRecollect,
  useSessionThreads,
  useSessionWork,
} from "../hooks/useSessions";
import { useLiveSessions } from "../hooks/useLiveSessions";
import { StateCard } from "@kb/ui/StateCard";
import LiveSessionsNowBand from "../components/LiveSessionsNowBand";
import type { PresenceLiveSet } from "../lib/sessionPresence";
import { useDocumentTitle } from "../hooks/useDocumentTitle";
import { useIsMobile } from "../hooks/useIsMobile";
import { useNowTick } from "../hooks/useNowTick";
import { useIdentity } from "../hooks/useArtifactHost";
import EmptyState from "../components/EmptyState";
import { Icon } from "@kb/ui/icons";
import { IconBtn, iconBtnClass } from "@kb/ui/IconBtn";
import { PageHeader } from "@kb/ui/PageHeader";
import { Sheet, type Detent } from "@kb/ui/Sheet";
import { StateMark, type StateMarkState } from "@kb/ui/StateMark";
import { openTermParam } from "../lib/termId";
import { ContinueInTerminal, useContinueEligible } from "../components/ContinueInTerminal";
import { IconLink } from "../components/sessions/IconLink";
import { MetaLine } from "../components/sessions/MetaLine";
import { useTerms } from "../terminal/useTerms";
import { joinHub } from "../terminal/hub/termHub";
import { loadPrefs } from "../terminal/hub/termPrefs";
import { needWord } from "../terminal/needs/needsYou";
import { ViewBar, type Cluster, type Control } from "@kb/ui/ViewBar";
import {
  fetchResearchRollup,
  fetchSession,
  fetchSessionFunnel,
  fetchSessionLedger,
  fetchSessionMemories,
  fetchSessionTouches,
  saveThreadAsList,
  type CommitOut,
  type DecisionOut,
  type ProjectOut,
  type RecollectSessionOut,
  type ResearchOut,
  type SessionCommentsResponse,
  type SessionDetail,
  type SessionFileOut,
  type SessionRow,
  type ThreadOut,
  type WorkGroupOut,
  type WorkResponse,
} from "../api/sessions";
import { useState } from "react";
import { sessionDisplayName } from "../lib/sessionDisplayName";
import { sessionRowTitle, sessionMetaParts } from "../lib/sessionRowParts";
import {
  CHECKS_CAPTION,
  NO_EDITS_LINE,
  NOT_EXTRACTED_LINE,
  UNCOMMITTED_LINE,
  checkWhen,
  ignoredEditsNote,
  notNamedLine,
  resumeEvidenceLines,
  rowEvidence,
  segmentCaption,
} from "../lib/sessionEvidence";
import { triggerDownload, sessionExportUrl } from "../lib/download";
import { dayBucket, dayHeading } from "../lib/time";
import {
  replayUrl,
  SESSIONS_SCROLL_EPHEMERAL,
  sessionsProjectsHomeUrl,
  sessionsProjectUrl,
  sessionsTreeFromSearch,
  sessionsWorklogUrl,
} from "../lib/sessionsUrl";
import {
  commitBadge,
  decisionBadge,
  errorBadge,
  harnessGlyph,
  outcomeLine,
  substanceBadge,
} from "../lib/sessionChips";
import {
  sessionPresence,
  presenceSummary,
  formatPresenceSummary,
  presenceStripLabel,
  PRESENCE_STRIP_TITLE,
} from "../lib/sessionPresence";
import {
  coldSeedSessionsView,
  loadLastSessionsView,
  saveLastSessionsView,
  loadHideSessionsTrivial,
  saveHideSessionsTrivial,
} from "../api/prefs";
import { artifactHref } from "../lib/artifactHref";
import { groupIdsByKb } from "../lib/idsPivot";
import IdsGalleryChip from "../components/IdsGalleryChip";
import CitationText from "../components/CitationText";
import { HandoffPanel } from "../components/HandoffPanel";
import { useCodeUrlForKb } from "../hooks/useCodeUrlForKb";
import { buildHubUrl } from "../terminal/hub/termHub";
import { DispatchLink } from "../components/dispatch/DispatchLink";
import { GuestsLink } from "../components/guests/GuestsDoors";

// DK-SESS-A - the icon of each desktop bar control (`bare`: icon only, the label stays as its name).
const DESK_CONTROL_ICONS: Record<string, { icon: ReactNode; bare?: boolean }> = {
  "view-list": { icon: <Icon.List aria-hidden="true" /> },
  "view-threads": { icon: <Icon.Branch aria-hidden="true" /> },
  "view-projects": { icon: <Icon.Folder aria-hidden="true" /> },
  "view-work": { icon: <Icon.Tasks aria-hidden="true" /> },
  "tree-flat": { icon: <Icon.ListBullet aria-hidden="true" /> },
  folder: { icon: <Icon.Folder aria-hidden="true" />, bare: true },
  harness: { icon: <Icon.Terminal aria-hidden="true" />, bare: true },
  "hide-trivial": { icon: <Icon.EyeOff aria-hidden="true" />, bare: true },
};

// v0.14 S8 — hover-prefetch delay. Long enough that a fast cursor
// sweep across the list doesn't fire N parallel fetches; short enough
// that a deliberate hover-then-click feels instant.
const PREFETCH_DELAY_MS = 300;

// HUBHOST — the ONE terminals affordance left on /sessions: a compact link to
// the hub with live counts from the shared `["terms"]` rows. Plain
// "Terminals" while there are none.
function TerminalsLink({ phone = false }: { phone?: boolean }) {
  const { terms } = useTerms();
  const { rows: liveRows } = useLiveSessions();
  // Same join + tiering as the hub header, so the two counts cannot disagree.
  const hub = useMemo(() => joinHub(terms, liveRows, loadPrefs()), [terms, liveRows]);
  const running = hub.filter((r) => r.tier !== "ended").length;
  const needs = hub.filter((r) => r.tier === "needs").length;
  const label = running === 0 ? "Terminals" : `Terminals (${running} running, ${needs} ${needWord(needs)})`;
  if (phone) {
    // PH2-SES-A - the head's trailing badge: the hub icon with the number that needs you (else the running
    // count); the full sentence is the accessible name.
    const n = needs > 0 ? needs : running;
    return (
      <Link
        to={buildHubUrl({})}
        className="kb-ses__terminals-badge"
        data-testid="sessions-terminals-link"
        aria-label={label}
        title={label}
      >
        <Icon.TerminalHub aria-hidden="true" />
        {n > 0 && (
          <span className={`kb-ses__terminals-count${needs > 0 ? " is-needs" : ""}`} aria-hidden="true">
            {n}
          </span>
        )}
      </Link>
    );
  }
  // DK-SESS-A - desktop: the same hub icon as the phone's badge, drawn as a ghost icon button in the page header
  // with the number that needs you (else the running count) as its badge. The full sentence stays the accessible
  // name (and the title), so "Terminals" is still what a role query matches.
  const n = needs > 0 ? needs : running;
  return (
    <Link
      to={buildHubUrl({})}
      className={iconBtnClass({ look: true, tone: needs > 0 ? "warn" : undefined, badge: n > 0 ? n : undefined, className: "kb-ses__terminals-btn" })}
      data-testid="sessions-terminals-link"
      aria-label={label}
      title={label}
    >
      <Icon.TerminalHub aria-hidden="true" />
      {n > 0 && (
        <span className="kb-ibtn__badge" aria-hidden="true">
          {n}
        </span>
      )}
    </Link>
  );
}

// v0.14 S5 — /sessions view. Mirrors /memory's three-column shell but
// swaps the salience-ranked table for a chronological list; sessions
// are inherently time-ordered, not rank-ordered. The right rail shows
// detail for the selected session (memories produced + touched
// artifacts), lazy-loaded.
export default function SessionsRoute() {
  const [params, setParams] = useSearchParams();
  const isMobile = useIsMobile();
  const location = useLocation();
  // PH2-SES-A - phone only: the search field opens from the head's Search icon (open from the start when a
  // query is already in the URL), and the `?focus=` sheet's detent. Neither is a stored preference.
  const [searchOpen, setSearchOpen] = useState(() => (params.get("q") ?? "") !== "");
  const [sheetDetent, setSheetDetent] = useState<Detent>("peek");
  const searchRef = useRef<HTMLInputElement | null>(null);
  const focusSearchNext = useRef(false);
  useEffect(() => {
    if (searchOpen && focusSearchNext.current) {
      focusSearchNext.current = false;
      searchRef.current?.focus();
    }
  }, [searchOpen]);
  // W3.D/S2 — scroll restoration (invariant #31), with the ephemeralParams
  // amendment: `?focus=` (S2's mobile-sheet trigger) is declared so a row
  // tap doesn't fragment the list's ONE scroll position into N per-focus
  // slots, and a back-nav to bare `/sessions` restores it. W7/LF-2 adds
  // `?follow=1` to the same set (KEY CONSTRAINTS #31): follow-mode toggles
  // are reader/list view state, not a distinct scrollable view.
  useScrollRestoration(location.pathname + location.search, SESSIONS_SCROLL_EPHEMERAL);
  // A1 — `folder=` is LEGACY-inbound-only (R12/C-17): the SPA never emits it
  // (sessionsUrl.ts never writes it), but an old bookmark/link keeps working.
  // W3.A — `project=` is the blessed P1-derived-key scoping axis this
  // builder emits.
  const folder = params.get("folder") ?? "";
  const project = params.get("project") ?? "";
  const query = params.get("q") ?? "";
  // BSHELL — a terminal lives at /terminals/:id. The legacy `/sessions?term=<id>`
  // deep link redirects there (replace: Back never lands on the old URL); an
  // invalid value is ignored.
  const legacyTermId = openTermParam(params.get("term"));
  const navigate = useNavigate();
  useEffect(() => {
    if (legacyTermId !== null) navigate(buildHubUrl({ id: legacyTermId }), { replace: true });
  }, [legacyTermId, navigate]);
  // W3.A/S1 — substance triage. Per this wave's build order: hiding trivial
  // captures defaults OFF (every session shown, including un-backfilled
  // NULL-substance rows — never hidden by omission); the control below
  // toggles it ON, which narrows to `routine,substantive`.
  const urlSubstance = params.get("substance");
  const hideTrivial = urlSubstance === "routine,substantive" || (urlSubstance === null && loadHideSessionsTrivial());
  // W5/I — the harness facet: `?harness=` csv, single-select in the UI
  // (multi-select is a straightforward csv extension if ever needed).
  const harness = params.get("harness") ?? "";
  // P7/W3.C — view mode: chronological list (default), narrative threads, or
  // the projects home.
  const rawView = params.get("view");
  const view: "list" | "threads" | "projects" | "work" =
    rawView === "threads" ? "threads" : rawView === "projects" ? "projects" : rawView === "work" ? "work" : "list";
  // A4 — collapsed (default, param absent — subagent children hide under
  // their root) vs flat (`?tree=flat` — every capture row shows). Unknown
  // values degrade to collapsed via the ONE parser (sessionsUrl.ts).
  const tree = sessionsTreeFromSearch(location.search);

  // D3 — a TRULY bare `/sessions` (no query string at all) promotes to the
  // remembered view (projects home, if the operator chose it before) — any
  // deep link (even just `?q=`) is left exactly where it points. One-shot
  // via a mount-only effect + ref guard, the `coldSeedKb`/`coldSeedShell`
  // shape.
  const seeded = useRef(false);
  useEffect(() => {
    if (seeded.current) return;
    seeded.current = true;
    const promoted = coldSeedSessionsView({
      search: window.location.search,
      lastSessionsView: loadLastSessionsView(),
    });
    if (promoted) setParams(new URLSearchParams({ view: promoted }), { replace: true });
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  const { rows, loading, loadingMore, fetching, error, loadMore, hasMore } = useSessions(
    folder || undefined,
    query || undefined,
    true,
    project || undefined,
    hideTrivial ? "routine,substantive" : undefined,
    harness || undefined,
    tree,
  );
  // W7 (R15/LF-1) — Tier-1 presence, polled while this page is mounted (the
  // "/sessions page" half of LF-1's "ONLY from /sessions or an open session
  // page" rule). Unconfigured/non-loopback daemons just report
  // `enabled:false` — presenceSet stays empty, every row falls back to its
  // Tier-0 chip untouched.
  const { presenceSet } = useSessionPresence(true);
  // LSC-4 — the Now band's live-status read (invariant #23's fifth
  // documented exception, hooks/useLiveSessions.ts). Always on: the whole
  // point is that the operator doesn't have to switch view/filters to see
  // it, and it's the SAME cached query the Header's WaitingChip reads (one
  // shared poll, not two).
  const { rows: liveRows, error: liveError } = useLiveSessions();
  // The Header's "N waiting" chip deep-links to
  // `/sessions#kb-now-waiting`. A hash on its own only auto-scrolls on a
  // fresh full navigation; an in-app SPA nav (or an already-open /sessions
  // tab) needs an explicit scroll — cheap, so it's done here rather than
  // skipped as "too expensive" (design §7). Re-runs when `liveRows` lands
  // so a hash that arrived before the band had data still resolves once it
  // does.
  useEffect(() => {
    if (location.hash !== "#kb-now-waiting") return;
    document.getElementById("kb-now-waiting")?.scrollIntoView({ block: "nearest" });
  }, [location.hash, liveRows]);
  // Shared wall clock for presence age labels (one tick / 30s, not per-row).
  const now = useNowTick(30_000);
  // FUWEBOPEN — gates the Now band's "Open terminal" link (the shared
  // once-per-session `/api/identity` read; no second request).
  const identity = useIdentity();
  const listPresenceSummary = useMemo(
    () => presenceSummary(rows, now, presenceSet),
    [rows, presenceSet, now],
  );
  const folders = useSessionFolders();
  const activeFolder = folder ? folders.find((f) => f.folder === folder) : null;
  const { threads, loading: threadsLoading } = useSessionThreads(
    view === "threads",
  );
  const { work, loading: workLoading } = useSessionWork(view === "work", project || undefined);
  // Always enabled (not gated on `view === "projects"`): the project PILL
  // (shown in every view) needs the label for the currently-scoped project,
  // not just the projects-home view. Cheap — one aggregate request, same
  // class as `useSessionFolders()` above.
  const { projects, loading: projectsLoading } = useSessionProjects();
  // W5/I — the set of harnesses actually present anywhere in the corpus
  // (union of every project's harness_mix keys), used ONLY to decide
  // whether the harness filter select is worth showing at all.
  const harnessSet = useMemo(() => {
    const s = new Set<string>();
    for (const p of projects) {
      for (const h of Object.keys(p.harness_mix)) s.add(h);
    }
    return s;
  }, [projects]);

  const setView = (next: "list" | "threads" | "projects" | "work") => {
    const p = new URLSearchParams(params);
    if (next !== "list") p.set("view", next);
    else p.delete("view");
    setParams(p, { replace: true });
    // D3 — persist ONLY the projects/list toggle (threads isn't part of the
    // remembered-landing axis).
    if (next === "projects" || next === "list") saveLastSessionsView(next);
  };

  const setHideTrivial = (next: boolean) => {
    const p = new URLSearchParams(params);
    if (next) p.set("substance", "routine,substantive");
    else p.delete("substance");
    setParams(p, { replace: true });
    // F2 — persist the user's choice to the preference
    saveHideSessionsTrivial(next);
  };

  const selectProject = (next: string) => {
    const p = new URLSearchParams(params);
    if (next) p.set("project", next);
    else p.delete("project");
    p.delete("focus");
    if (view === "projects") p.set("view", "list");
    setParams(p, { replace: true });
  };

  // P6 polish — debounce the search box: keep the input snappy (local `draft`)
  // but only commit to the URL ?q (which refetches /api/sessions) ~250ms after
  // the user stops typing. `searching` flags the in-flight gap for a hint.
  const [draft, setDraft] = useState(query);
  const searchTimer = useRef<ReturnType<typeof setTimeout> | null>(null);
  useEffect(() => {
    // Sync the input when ?q changes from outside (back/forward, folder switch).
    setDraft(query);
  }, [query]);
  // Cancel any pending commit on unmount, so navigating away (e.g. save-thread
  // → /lists) can't be clobbered by a trailing setParams from this route.
  useEffect(
    () => () => {
      if (searchTimer.current) clearTimeout(searchTimer.current);
    },
    [],
  );
  const onSearchChange = (val: string) => {
    setDraft(val);
    if (searchTimer.current) clearTimeout(searchTimer.current);
    const next = val.trim();
    searchTimer.current = setTimeout(() => {
      // Commit off the LIVE url at fire time, not a render-time closure: a
      // late debounce must (a) not yank the user back if they've navigated off
      // /sessions, and (b) preserve any view/folder set since (e.g. threads).
      if (!window.location.pathname.startsWith("/sessions")) return;
      const p = new URLSearchParams(window.location.search);
      if ((p.get("q") ?? "") === next) return;
      if (next) p.set("q", next);
      else p.delete("q");
      p.delete("focus");
      setParams(p, { replace: true });
    }, 250);
  };
  const searching = draft.trim() !== query;
  // P5 — two-lane search, lane B ("deep search" over the R1 digests). Lane A
  // is the existing metadata `q` box above (SQL LIKE, unchanged); lane B
  // fires the SAME committed `query` (not the live `draft`, so it shares one
  // debounce) through `/sessions/recollect`, scoped to the current project,
  // only in list view (threads/projects have their own search story) and
  // only past the 3-char gate (enforced inside the hook too).
  const { hits: deepHits, loading: deepLoading } = useSessionRecollect(
    query,
    project || undefined,
    view === "list",
  );
  useDocumentTitle("Sessions");

  const focused = params.get("focus");
  const selected = rows.find((r) => r.session_id === focused) ?? null;

  const selectFolder = (next: string) => {
    const p = new URLSearchParams(params);
    if (next) p.set("folder", next);
    else p.delete("folder");
    p.delete("focus"); // a focused session may not exist in the new folder
    setParams(p, { replace: true });
  };

  // W5/I — the harness facet: only shown when the corpus actually mixes
  // harnesses (per-project `harness_mix`, W3's `/sessions/projects` data) —
  // stays quiet for the common all-claude case, mirroring the CLI's/
  // folders-rollup's own "only surface when mixed" rule.
  const selectHarness = (next: string) => {
    const p = new URLSearchParams(params);
    if (next) p.set("harness", next);
    else p.delete("harness");
    p.delete("focus");
    setParams(p, { replace: true });
  };
  const {
    detail,
    memories,
    recalls,
    readings,
    files,
    decisions,
    commits,
    research,
    comments,
    loading: detailLoading,
  } = useSessionDetail(selected?.session_id ?? null);

  const select = (sid: string | null) => {
    const next = new URLSearchParams(params);
    if (sid) next.set("focus", sid);
    else next.delete("focus");
    setParams(next, { replace: true });
  };

  // PH2-SES-A - the mobile sheet is `@kb/ui/Sheet`, which owns the body scroll lock, Esc, scrim tap and the
  // platform close request (Android Back / swipe-back, never a history entry): ONE close path, so one Back
  // closes it once. This guard keeps a typed Esc (an input, textarea or editable inside the sheet) and any
  // modifier chord from dismissing it.
  const sheetIgnoreEscape = (e: KeyboardEvent) => {
    const t = e.target as HTMLElement | null;
    return (
      e.metaKey ||
      e.ctrlKey ||
      e.altKey ||
      (!!t && (t.tagName === "INPUT" || t.tagName === "TEXTAREA" || t.isContentEditable))
    );
  };

  // v0.14 S8 — warm the browser cache for the hovered session so the
  // detail flash on click is instant. Per-id timer guards against
  // accidental fire on a fast cursor sweep across the list.
  const prefetched = useRef<Set<string>>(new Set());
  const hoverTimer = useRef<ReturnType<typeof setTimeout> | null>(null);
  const prefetch = (sid: string) => {
    if (prefetched.current.has(sid)) return;
    if (hoverTimer.current) clearTimeout(hoverTimer.current);
    hoverTimer.current = setTimeout(() => {
      prefetched.current.add(sid);
      // Fire-and-forget — these calls populate the browser HTTP cache
      // so the useSessionDetail fetch on real click hits warm.
      void fetchSession(sid).catch(() => {});
      void fetchSessionMemories(sid).catch(() => {});
      void fetchSessionTouches(sid).catch(() => {});
    }, PREFETCH_DELAY_MS);
  };
  const cancelPrefetch = () => {
    if (hoverTimer.current) {
      clearTimeout(hoverTimer.current);
      hoverTimer.current = null;
    }
  };

  // v0.14 T3 — day-bucket the rows so the list has the same
  // chronological "Today / Yesterday / Month dd, yyyy" stripes the
  // History timeline uses. Rows are already started_at-DESC sorted
  // by the daemon's cross-kb fan-out; preserving that order inside
  // each bucket keeps the visual rhythm consistent.
  const bucketed = useMemo(() => {
    const groups = new Map<string, SessionRow[]>();
    for (const r of rows) {
      const key = dayBucket(r.started_at);
      const arr = groups.get(key);
      if (arr) arr.push(r);
      else groups.set(key, [r]);
    }
    return Array.from(groups.entries())
      .sort((a, b) => (a[0] < b[0] ? 1 : a[0] > b[0] ? -1 : 0))
      .map(([bucket, rs]) => ({ bucket, rows: rs }));
  }, [rows]);

  const activeProject = project
    ? projects.find((p) => p.project === project)
    : null;

  const countLabel = searching
    ? "searching…"
    : view === "threads"
      ? `${threads.length} ${threads.length === 1 ? "thread" : "threads"}`
      : view === "work"
        ? `${work.groups.length} ${work.groups.length === 1 ? "piece of work" : "pieces of work"}`
        : view === "projects"
          ? `${projects.length} ${projects.length === 1 ? "project" : "projects"}`
          : `${rows.length} ${rows.length === 1 ? "session" : "sessions"}`;
  const viewControl = (v: "list" | "threads" | "projects" | "work"): Control => ({
    id: `view-${v}`,
    label: v,
    kind: "toggle",
    active: view === v,
    onSelect: () => setView(v),
    attrs: { "data-testid": `sessions-view-${v}` },
  });
  // A4 — flat vs collapsed tree toggle. Writes `?tree=flat` (absent =
  // collapsed default); the other filters ride along untouched.
  const setTree = (next: "collapsed" | "flat") => {
    const p = new URLSearchParams(params);
    if (next === "flat") p.set("tree", "flat");
    else p.delete("tree");
    setParams(p, { replace: true });
  };
  // P6 / W3.C - the project-scoped header upgrades to the project card's own rollup (commit/error/harness
  // signals the plain folder facet never had); `activeFolder` stays the fallback for a legacy `folder=` link with
  // no resolved project. DK-SESS-A: a phone draws it below the count line as before; a desktop folds it into the
  // meta line.
  const projectStatsEl: ReactNode = activeProject ? (
          <div className="kb-ses__project" data-testid="sessions-project-stats">
            <strong className="kb-ses__project-name" title={activeProject.project}>
              {activeProject.label}
            </strong>
            <span className="kb-ses__project-stats">
              {activeProject.count} sessions ·{" "}
              {projectSpan(activeProject.earliest, activeProject.latest)} ·{" "}
              {activeProject.edited_total} files edited ·{" "}
              {formatTokens(activeProject.token_total)} tok
              {commitBadge(activeProject.commit_total) && (
                <> · {commitBadge(activeProject.commit_total)}</>
              )}
              {errorBadge(activeProject.error_sessions) && (
                <> · {errorBadge(activeProject.error_sessions)}</>
              )}
            </span>
          </div>
        ) : (
          activeFolder && (
            <div className="kb-ses__project" data-testid="sessions-project-stats">
              <strong className="kb-ses__project-name" title={activeFolder.folder}>
                {activeFolder.label}
              </strong>
              <span className="kb-ses__project-stats">
                {activeFolder.count} sessions ·{" "}
                {projectSpan(activeFolder.earliest, activeFolder.latest)} ·{" "}
                {activeFolder.edited_total} files edited ·{" "}
                {formatTokens(activeFolder.token_total)} tok
              </span>
            </div>
          )
        );

  const clusters: Cluster[] = [
    {
      label: "View",
      controls: [
        viewControl("list"),
        viewControl("threads"),
        viewControl("projects"),
        viewControl("work"),
        {
          id: "tree-flat",
          label: "flat",
          kind: "toggle" as const,
          active: tree === "flat",
          onSelect: () => setTree(tree === "flat" ? "collapsed" : "flat"),
          attrs: { "data-testid": "sessions-tree-flat" },
        },
      ],
    },
    {
      label: "Filters",
      controls: [
        ...(folders.length > 0 && !project
          ? [
              {
                id: "folder",
                label: "folder",
                kind: "select" as const,
                value: folder,
                onSelect: (v?: string) => selectFolder(v ?? ""),
                options: [
                  { value: "", label: "all folders" },
                  ...folders.map((f) => ({ value: f.folder, label: `${f.label} (${f.count})` })),
                ],
                attrs: { "data-testid": "sessions-folder-filter" },
              },
            ]
          : []),
        // W5/I — harness facet: only worth a control when the corpus actually
        // mixes harnesses.
        ...(harnessSet.size > 1
          ? [
              {
                id: "harness",
                label: "harness",
                kind: "select" as const,
                value: harness,
                onSelect: (v?: string) => selectHarness(v ?? ""),
                options: [
                  { value: "", label: "all harnesses" },
                  ...[...harnessSet].sort().map((h) => ({ value: h, label: `${harnessGlyph(h)} ${h}` })),
                ],
                attrs: { "data-testid": "sessions-harness-filter" },
              },
            ]
          : []),
        // W3.A/S1 — husk triage: hidden (never applied) by default; ON narrows
        // to routine+substantive. NULL substance always counts as substantive
        // server-side, so this can never hide un-backfilled history.
        {
          id: "hide-trivial",
          label: "hide trivial",
          kind: "toggle",
          active: hideTrivial,
          onSelect: () => setHideTrivial(!hideTrivial),
          attrs: { "data-testid": "sessions-hide-trivial" },
        },
      ],
    },
    // P6 — sessions-scoped keyword search (lane A, metadata); drawn by
    // renderControl as an <input>.
    { label: "Find", controls: [{ id: "search", label: "search", kind: "button" }] },
  ];

  // DK-SESS-A - the desktop bar's icon vocabulary, applied to a COPY of the clusters so the phone's sheet (which
  // reads the same clusters) is untouched. The views are icon-led (icon + word), `flat` keeps its word (an icon
  // alone is ambiguous), hide-trivial is an icon toggle and the folder and harness selects drop their printed
  // label; every control keeps its name (`aria-label`, `title`) and its testid.
  const deskClusters: Cluster[] = clusters.map((cl) => ({
    ...cl,
    controls: cl.controls.map((c): Control => {
      const d = DESK_CONTROL_ICONS[c.id];
      return d ? { ...c, icon: d.icon, ...(d.bare ? { iconOnly: true } : {}) } : c;
    }),
  }));

  return (
    <div className="kb-ses" data-testid="sessions-view">
      <main className="kb-ses__main">
        {isMobile && <WorklogTabs />}
        {isMobile ? (
          <>
            {/* PH2-SES-A - ONE 44 px head: [project pill][Search][Filter][Terminals]. The ViewBar rides in
                `overflow="sheet"` mode with nothing visible (maxVisible 0): its clusters (View, hide trivial,
                folder, harness) live in the sheet behind the Filter icon, and the Find cluster is the Search
                icon's own field below. */}
            <div className="kb-ses__head kb-ses__head--phone">
              <h1>sessions</h1>
              <Link
                to={sessionsProjectsHomeUrl()}
                className={`kb-ses__project-pill${project ? " is-pinned" : ""}`}
                onClick={() => saveLastSessionsView("projects")}
                data-testid="sessions-project-pill"
                title="browse projects"
              >
                {activeProject?.label ?? (project || "all projects")}
              </Link>
              {project && (
                <button
                  type="button"
                  className="kb-ses__project-pill-clear"
                  onClick={() => selectProject("")}
                  title="clear project scope"
                  aria-label="clear project scope"
                  data-testid="sessions-project-clear"
                >
                  <Icon.X />
                </button>
              )}
              <IconBtn
                label={searchOpen ? "Close search" : "Search sessions"}
                icon={<Icon.Search aria-hidden="true" />}
                testId="sessions-search-toggle"
                aria-pressed={searchOpen}
                className="kb-ses__head-btn"
                onClick={() => {
                  if (searchOpen) {
                    if (draft !== "") onSearchChange("");
                    setSearchOpen(false);
                  } else {
                    focusSearchNext.current = true;
                    setSearchOpen(true);
                  }
                }}
              />
              <div className="kb-ses__viewbar">
                <ViewBar
                  ariaLabel="Sessions view"
                  clusters={clusters.filter((c) => c.label !== "Find")}
                  maxVisible={0}
                  overflow="sheet"
                  moreIcon={<Icon.Filter aria-hidden="true" />}
                  moreLabel="View and filters"
                />
              </div>
              {/* HUBHOST - terminals live in the hub; one compact door here. */}
              {identity?.terminal_admitted === true && <TerminalsLink phone />}
              {/* DISP14 - the Dispatch board door; renders only when GET /api/dispatch answers 200. */}
              <DispatchLink phone />
              {/* GSPA1 - the Guests board door; renders only when /api/identity says [guest] is on. */}
              <GuestsLink phone />
            </div>
            {searchOpen && (
              <div className="kb-ses__searchrow">
                <input
                  ref={searchRef}
                  type="search"
                  className="kb-ses__search"
                  data-testid="sessions-search"
                  aria-label="search sessions"
                  placeholder="search sessions…"
                  value={draft}
                  onChange={(e) => onSearchChange(e.target.value)}
                />
              </div>
            )}
            {/* The activity and presence strips fold into this ONE count line. */}
            <p className="kb-ses__countline" data-testid="sessions-count-line">
              <span>{countLabel}</span>
              {view === "list" && rows.length > 0 && (
                <span data-testid="sessions-presence-strip" title={PRESENCE_STRIP_TITLE}>
                  {" · "}
                  {presenceStripLabel(listPresenceSummary)}
                </span>
              )}
              {view !== "projects" && (
                <SessionsActivityStrip
                  folder={folder}
                  project={project}
                  onSelectFolder={selectFolder}
                  inline
                />
              )}
            </p>
          </>
        ) : (
          <>
        {/* DK-SESS-A - ONE head row (the shared PageHeader): the title and the project pill on the left, the
            Worklog tabs and the Terminals door on the right. W3.C/P6: the project pill dims to "click to pin"
            outside a project scope (the #33 kb-select precedent) and opens projects home when clicked; independent
            of the view toggle (a project can be pinned while browsing list OR threads). A real `Link` (the ONE
            sessionsUrl.ts builder, R12), so it is ctrl/cmd-clickable like every other nav affordance. */}
        <PageHeader
          size="title"
          className="kb-ses__head"
          title="sessions"
          meta={
            <>
              <Link
                to={sessionsProjectsHomeUrl()}
                className={`kb-ses__project-pill${project ? " is-pinned" : ""}`}
                onClick={() => saveLastSessionsView("projects")}
                data-testid="sessions-project-pill"
                title="browse projects"
              >
                {activeProject?.label ?? (project || "all projects")}
              </Link>
              {project && (
                <button
                  type="button"
                  className="kb-ses__project-pill-clear"
                  onClick={() => selectProject("")}
                  title="clear project scope"
                  aria-label="clear project scope"
                  data-testid="sessions-project-clear"
                >
                  <Icon.X />
                </button>
              )}
            </>
          }
          actions={
            <>
              <WorklogTabs />
              {/* HUBHOST — terminals live in the hub; one compact door here. */}
              {identity?.terminal_admitted === true && <TerminalsLink />}
              {/* DISP14 - the Dispatch board door; renders only when GET /api/dispatch answers 200. */}
              <DispatchLink />
              {/* GSPA1 - the Guests board door; renders only when /api/identity says [guest] is on. */}
              <GuestsLink />
            </>
          }
        />
        {/* OL R4 — ONE control row: View · Filters · Find. DK-SESS-A: the views are icon-led, hide-trivial is an
            icon toggle, the folder and harness selects are compact (icon, no printed label), and the count moved
            to the meta line below. The View buttons are toggles (not a segment) so each keeps its own testid. */}
        <div className="kb-ses__viewbar">
          <ViewBar
            ariaLabel="Sessions view"
            clusters={deskClusters}
            hideLegends
            renderControl={(c, node) =>
              c.id === "search" ? (
                <input
                  type="search"
                  className="kb-ses__search"
                  data-testid="sessions-search"
                  aria-label="search sessions"
                  placeholder="search sessions…"
                  value={draft}
                  onChange={(e) => onSearchChange(e.target.value)}
                />
              ) : (
                node
              )
            }
          />
        </div>

        {/* ONE quiet line under the bar: the count, the presence counts (LF-1/S2: "N live · M active" from the
            visible rows, list view only), the activity funnel + research rollup (A-w2; scoped by the folder
            filter AND/OR the project filter) and, when a project is pinned, its rollup. */}
        <MetaLine testId="sessions-meta-line">
          <span className="kb-ses__count" data-testid="sessions-count">
            {countLabel}
          </span>
          {view === "list" && rows.length > 0 && (
            <span className="kb-ses__presence-strip" data-testid="sessions-presence-strip" title={PRESENCE_STRIP_TITLE}>
              {presenceStripLabel(listPresenceSummary)}
            </span>
          )}
          {view !== "projects" && (
            <SessionsActivityStrip folder={folder} project={project} onSelectFolder={selectFolder} meta />
          )}
          {projectStatsEl}
        </MetaLine>
          </>
        )}

        {/* P6 — per-project timeline header: the selected folder's rollups. */}
        {/* W3.C/P6 — the project-scoped header upgrades to the project card's
            own rollup (commit/error/harness signals the plain folder facet
            never had); `activeFolder` stays the fallback for a legacy
            `folder=` link with no resolved project. */}
        {isMobile && projectStatsEl}

        {error && (
          <div className="kb-ses__empty kb-ses__empty--err">
            failed to load: {error}
          </div>
        )}

        {/* W3.C/P6 — the projects home: a card per registry entry /
            auto-project, entered via the view toggle or the project pill. */}
        {view === "projects" && (
          <ProjectsHomeView
            projects={projects}
            loading={projectsLoading}
            rows={rows}
            presenceSet={presenceSet}
            now={now}
          />
        )}

        {/* P7 — narrative threads view. */}
        {view === "threads" && (
          <ThreadsView
            threads={threads}
            loading={threadsLoading}
            focused={focused}
            onSelect={select}
            onPrefetch={prefetch}
            onCancelPrefetch={cancelPrefetch}
            presenceSet={presenceSet}
            now={now}
          />
        )}

        {/* A6 — pieces of work by the named ladder. */}
        {view === "work" && (
          <SessionWorkView work={work} loading={workLoading} />
        )}

        {view === "list" && (
          <>
            {/* LSC-4 — the Now band: three live lanes above the historical
                day-buckets below. Independent of `rows`/`loading` (a live
                signal, not a page over history) — it renders nothing on its
                own when the fleet is quiet, per design §7. */}
            <LiveSessionsNowBand
              rows={liveRows}
              now={now}
              terminalAdmitted={identity?.terminal_admitted === true}
              fetchError={liveError}
            />
            {loading && <div className="kb-ses__empty">loading…</div>}
            {!loading && !error && rows.length === 0 && (
              <EmptyState
                icon={<Icon.Terminal />}
                title="no sessions yet"
                hint="Sessions appear once a transcript lands in a memory-scope corpus (the kb-capture Stop hook)."
              />
            )}
            {!loading && rows.length > 0 && (
              <>
                <div className="kb-ses__buckets" aria-label="captured sessions">
                  {bucketed.map((group) => (
                    <section className="kb-ses__bucket" key={group.bucket}>
                      <h3 className="kb-ses__bucket-head">
                        {dayHeading(group.bucket)}
                        <span className="kb-ses__bucket-count">
                          {group.rows.length}
                        </span>
                      </h3>
                      <ol className="kb-ses__list">
                        {group.rows.map((r) => (
                          <SessionListRow
                            key={`${r.kb}:${r.artifact_id}`}
                            row={r}
                            isSelected={focused === r.session_id}
                            onSelect={() => select(r.session_id)}
                            onPrefetch={() => prefetch(r.session_id)}
                            onCancelPrefetch={cancelPrefetch}
                            presenceSet={presenceSet}
                            now={now}
                          />
                        ))}
                      </ol>
                    </section>
                  ))}
                </div>
                {hasMore && (
                  <div className="kb-ses__more">
                    <button
                      type="button"
                      className="kb-ses__more-btn"
                      onClick={loadMore}
                      disabled={fetching}
                      data-testid="sessions-load-more"
                    >
                      {loadingMore ? "loading…" : "load older sessions"}
                    </button>
                  </div>
                )}
              </>
            )}
            {/* P5 — two-lane search, lane B: "in content — ranked". Only past
                the 3-char gate; labelled distinctly from lane A above so a
                hit's provenance (metadata match vs. digest match) is never
                ambiguous. */}
            {query.trim().length >= 3 && (
              <DeepSearchResults
                hits={deepHits}
                loading={deepLoading}
                focused={focused}
                onSelect={select}
              />
            )}
          </>
        )}
      </main>

      {/* S2 — desktop DOM byte-identical to pre-W3 (this <aside> renders
          unconditionally, same as before); on mobile it is REPLACED by the
          bottom sheet below (a fixed-position sibling, not this column). */}
      {!isMobile && (
        <aside className="kb-ses__rail" aria-label="session details">
          {!selected && (
            <StateCard
              kind="empty"
              size="inline"
              title="No session selected"
              reason="Select a session to see its produced memories and touched artifacts."
            />
          )}
          {selected && (
            <SessionInspector
              row={selected}
              detail={detail}
              memories={memories}
              recalls={recalls}
              readings={readings}
              files={files}
              decisions={decisions}
              commits={commits}
              research={research}
              comments={comments}
              loading={detailLoading}
            />
          )}
        </aside>
      )}

      {/* S2 — mobile bottom sheet: sheet visibility IS `?focus=` present, so a shared `/sessions?focus=X` link
          opens straight into it (URL truth, #23 ethos — no second "is the sheet open" state). PH2-SES-A: it is
          `@kb/ui/Sheet` now (slim handle, peek/full detents, scrim, Esc, Back); the old reader-tools scrim and
          sheet-head classes are gone from this surface. */}
      {isMobile && selected && (
        <Sheet
          open
          detent={sheetDetent}
          onDetentChange={setSheetDetent}
          onClose={() => {
            setSheetDetent("peek");
            select(null);
          }}
          title="Session details"
          titleHidden
          slim
          peek="fit"
          full="92dvh"
          id="kb-sessions-sheet"
          ignoreEscape={sheetIgnoreEscape}
        >
          <SessionInspector
            row={selected}
            detail={detail}
            memories={memories}
            recalls={recalls}
            readings={readings}
            files={files}
            decisions={decisions}
            commits={commits}
            research={research}
            comments={comments}
            loading={detailLoading}
            asSheet
            onMobileClose={() => {
              setSheetDetent("peek");
              select(null);
            }}
          />
        </Sheet>
      )}
    </div>
  );
}

// W3.C/P6 — the projects home: card per registry entry / auto-project.
// Empty-registry cold start still reads useful (auto-projects, labelled by
// basename). Click → scopes the whole page to that project + switches to
// list view (`selectProject`, above).
function ProjectsHomeView({
  projects,
  loading,
  rows,
  presenceSet,
  now,
}: {
  projects: ProjectOut[];
  loading: boolean;
  rows: SessionRow[];
  presenceSet: PresenceLiveSet;
  now: number;
}) {
  if (loading) return <div className="kb-ses__empty">loading…</div>;
  if (projects.length === 0) {
    return (
      <EmptyState
        icon={<Icon.Terminal />}
        title="no projects yet"
        hint="Projects appear once a captured session resolves a working directory. Declare `[projects.*]` in kb.toml to name + merge them."
      />
    );
  }
  return (
    <div className="kb-ses__projects" aria-label="projects home" data-testid="sessions-projects-home">
      {projects.map((p) => {
        const harnessEntries = Object.entries(p.harness_mix).sort((a, b) => b[1] - a[1]);
        return (
          <div key={p.project} className="kb-ses__project-card">
            {/* W6 (moonshots M4) — the ledger toggle below is a SIBLING of
                this Link, never nested inside it: an <a> containing another
                interactive element is invalid HTML (browsers split the
                anchor at the nested control), so the click-through-to-
                project affordance and the ledger affordance live at the same
                level inside one bordered wrapper. */}
            <Link
              className="kb-ses__project-card-link"
              to={sessionsProjectUrl(p.project)}
              data-testid="session-project-card"
            >
              <span className="kb-ses__project-card-head">
                <strong>{p.label}</strong>
                <span className={`kb-ses__project-card-src kb-ses__project-card-src--${p.source}`}>
                  {p.source === "registry" ? "declared" : "auto"}
                </span>
              </span>
              <span className="kb-ses__project-card-stats">
                {p.count} sessions · {projectSpan(p.earliest, p.latest)}
                {/* LF-1/S2 — project card presence strip: reuse the same presenceSummary
                    logic for live/active counts from project-scoped sessions. */}
                {(() => {
                  const projectRows = rows.filter((r) => r.project_key === p.project);
                  const summary = presenceSummary(projectRows, now, presenceSet);
                  return summary.live > 0 || summary.active > 0
                    ? ` · ${formatPresenceSummary(summary)}`
                    : "";
                })()}
              </span>
              <span className="kb-ses__project-card-stats">
                {commitBadge(p.commit_total) && <span>{commitBadge(p.commit_total)}</span>}
                {errorBadge(p.error_sessions) && (
                  <span title={`${p.error_sessions} sessions with errors`}>
                    {errorBadge(p.error_sessions)}
                  </span>
                )}
                {p.edited_total} files edited · {formatTokens(p.token_total)} tok
              </span>
              {harnessEntries.length > 0 && (
                <span className="kb-ses__project-card-harness">
                  {harnessEntries.map(([h, n]) => (
                    <span key={h} title={`${h}: ${n}`}>
                      {harnessGlyph(h)} {n}
                    </span>
                  ))}
                </span>
              )}
            </Link>
            <ProjectLedgerSection project={p.project} />
          </div>
        );
      })}
    </div>
  );
}

// W6 (moonshots M4) — a per-project "Ledger" disclosure on the projects
// home card: collapsed by default (no fetch until expanded — N project
// cards must not fire N eager queries on page load), then a compact
// day-grouped list (last 7 days, quiet days omitted) reusing sessionChips'
// vocabulary and linking rows via sessionsUrl (`sessionsWorklogUrl`). Lives
// as a SIBLING of the card's `<Link>` (see the comment above), never nested
// inside it.
const LEDGER_DAYS = 7;

function ProjectLedgerSection({ project }: { project: string }) {
  const [expanded, setExpanded] = useState(false);
  const query = useQuery({
    queryKey: ["sessions", "ledger", project, LEDGER_DAYS] as const,
    queryFn: ({ signal }) => fetchSessionLedger(project, LEDGER_DAYS, signal),
    staleTime: Infinity,
    enabled: expanded,
  });
  const activeDays = (query.data?.days_out ?? []).filter(
    (d) => d.sessions.length > 0 || d.commits.length > 0 || d.decisions_count > 0,
  );
  return (
    <div className="kb-ses__project-ledger">
      <button
        type="button"
        className="kb-ses__project-ledger-toggle"
        aria-expanded={expanded}
        data-testid="project-ledger-toggle"
        onClick={() => setExpanded((v) => !v)}
      >
        {expanded ? "▾" : "▸"} ledger · last {LEDGER_DAYS}d
      </button>
      {expanded && (
        <div className="kb-ses__project-ledger-body" data-testid="project-ledger-body">
          {query.isLoading && <span className="kb-ses__empty">loading…</span>}
          {!query.isLoading && activeDays.length === 0 && (
            <span className="kb-ses__empty">no captures this week</span>
          )}
          {activeDays.length > 0 && (
            <ul className="kb-ses__project-ledger-days">
              {activeDays.map((d) => (
                <li key={d.date} className="kb-ses__project-ledger-day">
                  <span className="kb-ses__project-ledger-date">{d.date}</span>
                  <span className="kb-ses__project-ledger-sessions">
                    {d.sessions.map((s) => (
                      <Link
                        key={s.sid}
                        to={sessionsWorklogUrl(s.sid, project)}
                        className="kb-ses__project-ledger-session"
                        title={s.outcome ?? s.display_name}
                      >
                        {s.display_name}
                      </Link>
                    ))}
                    {commitBadge(d.commits.length) && (
                      <span title={`${d.commits.length} commits`}>
                        {commitBadge(d.commits.length)}
                      </span>
                    )}
                    {decisionBadge(d.decisions_count) && (
                      <span title={`${d.decisions_count} decisions`}>
                        {decisionBadge(d.decisions_count)}
                      </span>
                    )}
                  </span>
                </li>
              ))}
            </ul>
          )}
        </div>
      )}
    </div>
  );
}

// P5 — lane B of the two-lane search: "in content — ranked". Each hit shows
// why it matched (the digest excerpt) + the same substance/staleness signals
// `kb recollect` surfaces on the CLI, never buried.
function DeepSearchResults({
  hits,
  loading,
  focused,
  onSelect,
}: {
  hits: RecollectSessionOut[];
  loading: boolean;
  focused: string | null;
  onSelect: (sid: string) => void;
}) {
  if (!loading && hits.length === 0) return null;
  return (
    <section className="kb-ses__deep" aria-label="in content — ranked" data-testid="sessions-deep-search">
      <h3 className="kb-ses__deep-head">in content — ranked</h3>
      {loading && <div className="kb-ses__empty">searching…</div>}
      {!loading && (
        <ol className="kb-ses__list">
          {hits.map((h) => (
            <li
              key={`${h.kb}:${h.session_id}`}
              className={`kb-ses__row${focused === h.session_id ? " is-selected" : ""}`}
              data-testid="session-deep-hit"
            >
              <button
                type="button"
                className="kb-ses__row-btn"
                onClick={() => onSelect(h.session_id)}
              >
                <span className="kb-ses__row-line1">
                  <span className="kb-ses__row-name">{h.display_name}</span>
                  {h.stale && <span className="kb-ses__row-stale">stale</span>}
                </span>
                {h.summary && (
                  <span className="kb-ses__row-preview">{h.summary}</span>
                )}
                <span className="kb-ses__row-stats">
                  {h.folder && <span className="kb-ses__row-folder">{h.folder}</span>}
                  <span title="match score">score {h.score.toFixed(2)}</span>
                  <span>{h.age_days}d ago</span>
                  {commitBadge(h.commit_count) && <span>{commitBadge(h.commit_count)}</span>}
                  {errorBadge(h.error_count) && <span>{errorBadge(h.error_count)}</span>}
                </span>
              </button>
            </li>
          ))}
        </ol>
      )}
    </section>
  );
}

// A-w2 (wave-1 wire-don't-build) — the activity funnel + research-rollup
// endpoints (R9) shipped server-side with no SPA caller. One quiet header
// line: the funnel's real stages in their own order (searched → opened →
// edited → committed → commented, per FunnelStageOut) plus a distinct
// research-topic count. Both queries ride the SAME `folder` filter the
// sessions list already exposes (the dropdown above), so switching folders
// re-scopes the strip for free — no new filter axis. None of the per-stage
// numbers has a matching filter in the sessions list to click into (there's
// no `?stage=`), so they render as plain text; the one number that DOES
// have an existing filter to anchor into is the top contributing folder
// behind the research count (shown only in the unscoped view), which reuses
// the existing folder-select filter via `onSelectFolder`. Calm: no cards, no
// charts, hidden entirely when there's nothing to show (mirrors
// ResurfaceStrip's anti-feature contract).
function SessionsActivityStrip({
  folder,
  project,
  onSelectFolder,
  inline = false,
  meta = false,
}: {
  folder: string;
  project: string;
  onSelectFolder: (folder: string) => void;
  /// DK-SESS-A - desktop: one span for the meta line (stages joined by the line's own `·`, the top-folder filter button kept).
  meta?: boolean;
  /// PH2-SES-A - phone: plain spans for the one count line (no block, no filter button: the folder filter lives in the sheet).
  inline?: boolean;
}) {
  const funnelQuery = useQuery({
    queryKey: ["sessions", "funnel", folder || undefined, project || undefined] as const,
    queryFn: ({ signal }) =>
      fetchSessionFunnel(folder || undefined, signal, project || undefined),
    staleTime: Infinity,
  });
  // limit=50 (the server's max top-N, sessions.rs::ROLLUP_MAX_TOP_N) rather
  // than its default 5 — the strip only needs a COUNT + the top folder, so
  // asking for the fullest available per-folder slice keeps that count a
  // closer approximation of "distinct topics" than the UI-display default.
  const rollupQuery = useQuery({
    queryKey: [
      "sessions",
      "research-rollup",
      folder || undefined,
      50,
      project || undefined,
    ] as const,
    queryFn: ({ signal }) =>
      fetchResearchRollup(folder || undefined, 50, signal, project || undefined),
    staleTime: Infinity,
  });

  const stages = funnelQuery.data?.stages ?? [];
  const rollupFolders = rollupQuery.data ?? [];
  const researchTopics = rollupFolders.reduce((n, f) => n + f.queries.length, 0);
  const topFolder =
    !folder && !project && rollupFolders.length > 0
      ? [...rollupFolders].sort(
          (a, b) =>
            b.queries.reduce((n, q) => n + q.count, 0) -
            a.queries.reduce((n, q) => n + q.count, 0),
        )[0]
      : null;

  if (stages.length === 0 && researchTopics === 0) return null;

  if (meta) {
    return (
      <span className="kb-ses__funnel kb-ses__funnel--meta" data-testid="sessions-funnel">
        {stages.map((s, i) => (
          <span key={s.stage} className="kb-ses__funnel-stage">
            {i > 0 && <span className="kb-ses__funnel-sep">·</span>}
            <b>{s.sessions.toLocaleString()}</b> {s.stage}
          </span>
        ))}
        {researchTopics > 0 && (
          <span className="kb-ses__funnel-stage">
            {stages.length > 0 && <span className="kb-ses__funnel-sep">·</span>}
            <b>{researchTopics.toLocaleString()}</b> {researchTopics === 1 ? "research topic" : "research topics"}
            {topFolder && (
              <>
                {" "}
                (top:{" "}
                <button
                  type="button"
                  className="kb-ses__funnel-link"
                  onClick={() => onSelectFolder(topFolder.folder)}
                  title={`filter sessions to ${topFolder.folder}`}
                >
                  {topFolder.label}
                </button>
                )
              </>
            )}
          </span>
        )}
      </span>
    );
  }

  if (inline) {
    return (
      <span className="kb-ses__funnel kb-ses__funnel--inline" data-testid="sessions-funnel">
        {stages.map((s) => (
          <span key={s.stage} className="kb-ses__funnel-stage">
            {" · "}
            <b>{s.sessions.toLocaleString()}</b> {s.stage}
          </span>
        ))}
        {researchTopics > 0 && (
          <span className="kb-ses__funnel-stage">
            {" · "}
            <b>{researchTopics.toLocaleString()}</b>{" "}
            {researchTopics === 1 ? "research topic" : "research topics"}
          </span>
        )}
      </span>
    );
  }

  return (
    <div className="kb-ses__funnel" data-testid="sessions-funnel">
      {stages.map((s, i) => (
        <span key={s.stage} className="kb-ses__funnel-stage">
          {i > 0 && <span className="kb-ses__funnel-sep">·</span>}
          <b>{s.sessions.toLocaleString()}</b> {s.stage}
        </span>
      ))}
      {researchTopics > 0 && (
        <span className="kb-ses__funnel-stage">
          {stages.length > 0 && <span className="kb-ses__funnel-sep">·</span>}
          <b>{researchTopics.toLocaleString()}</b>{" "}
          {researchTopics === 1 ? "research topic" : "research topics"}
          {topFolder && (
            <>
              {" "}
              (top:{" "}
              <button
                type="button"
                className="kb-ses__funnel-link"
                onClick={() => onSelectFolder(topFolder.folder)}
                title={`filter sessions to ${topFolder.folder}`}
              >
                {topFolder.label}
              </button>
              )
            </>
          )}
        </span>
      )}
    </div>
  );
}

// P8 — "save as list": materialise a thread into an editable kb-list/1 list,
// then jump to it. Disabled while saving; shows a transient confirmation.
//
// CT-E5 — this button now asks for the NARRATIVE list: each session expands
// into capture → files touched → memories produced → memories recalled, and
// the sessions run OLDEST-first (the thread payload is newest-first for the
// feed; a story runs forwards). Still ONE button, one home for the action
// (#30) — the flat shape stays reachable on the route/CLI for callers that
// pinned it.
function SaveThreadButton({ thread }: { thread: ThreadOut }) {
  const navigate = useNavigate();
  const [state, setState] = useState<"idle" | "saving">("idle");
  const onSave = async (e: React.MouseEvent) => {
    e.stopPropagation();
    if (state === "saving" || thread.sessions.length === 0) return;
    setState("saving");
    const kb = thread.sessions[0].kb;
    const ids = thread.sessions.map((s) => s.artifact_id).reverse();
    const res = await saveThreadAsList(
      kb,
      thread.title || thread.label,
      ids,
      true,
    );
    setState("idle");
    if (res)
      navigate(
        `/lists/${encodeURIComponent(res.kb)}/${encodeURIComponent(res.list_id)}`,
      );
  };
  return (
    <button
      type="button"
      className="kb-ses__thread-save"
      onClick={onSave}
      disabled={state === "saving"}
      data-testid="thread-save-as-list"
      title="Save this thread's story as an editable reading list — capture, files touched, memories produced, memories recalled"
    >
      {state === "saving" ? "saving…" : "save as list"}
    </button>
  );
}

// P7 — the narrative-threads view: each thread is a folder + time-contiguous
// run of sessions, newest thread first, sessions newest-first within.
function ThreadsView({
  threads,
  loading,
  focused,
  onSelect,
  onPrefetch,
  onCancelPrefetch,
  presenceSet,
  now,
}: {
  threads: ThreadOut[];
  loading: boolean;
  focused: string | null;
  onSelect: (sid: string) => void;
  onPrefetch: (sid: string) => void;
  onCancelPrefetch: () => void;
  presenceSet: PresenceLiveSet;
  now: number;
}) {
  if (loading) return <div className="kb-ses__empty">loading…</div>;
  if (threads.length === 0)
    return (
      <EmptyState
        icon={<Icon.Terminal />}
        title="no threads yet"
        hint="Threads cluster sessions in the same folder that ran close together in time."
      />
    );
  return (
    <div className="kb-ses__threads" aria-label="narrative threads">
      {threads.map((t) => (
        <section
          className="kb-ses__thread"
          key={`${t.folder}:${t.started_at}`}
          data-testid="session-thread"
        >
          <h3 className="kb-ses__thread-head">
            <span className="kb-ses__thread-title" title={t.folder}>
              {t.title}
            </span>
            <span className="kb-ses__thread-meta">
              {t.label} · {t.count} session{t.count === 1 ? "" : "s"} ·{" "}
              {projectSpan(t.started_at, t.ended_at)}
              <SaveThreadButton thread={t} />
            </span>
          </h3>
          <ol className="kb-ses__list">
            {t.sessions.map((r) => (
              <SessionListRow
                key={`${r.kb}:${r.artifact_id}`}
                row={r}
                isSelected={focused === r.session_id}
                onSelect={() => onSelect(r.session_id)}
                onPrefetch={() => onPrefetch(r.session_id)}
                onCancelPrefetch={onCancelPrefetch}
                presenceSet={presenceSet}
                now={now}
              />
            ))}
          </ol>
        </section>
      ))}
    </div>
  );
}

// A6 — the work view: pieces of work by the fixed named ladder. Each
// group renders its first member's title, a plain-words term caption, the
// shape counts, and its members as links to their session pages.
const WORK_TERM_CAPTIONS: Record<string, string> = {
  tree: "subagent tree",
  job: "same job",
  slate_take: "slate takeover",
  segment: "segment chain",
  cwd_time: "same folder, close in time",
  alone: "alone",
};

export function SessionWorkView({
  work,
  loading,
}: {
  work: WorkResponse;
  loading: boolean;
}) {
  if (loading) return <div className="kb-ses__empty">loading…</div>;
  return (
    <div className="kb-ses__work" aria-label="pieces of work">
      {work.groups.length === 0 ? (
        <StateCard
          kind="empty"
          title="no pieces of work yet"
          reason="Sessions appear here once a transcript lands in the window."
        />
      ) : (
        work.groups.map((g) => <WorkGroupSection key={g.key} group={g} />)
      )}
      {work.skipped.length > 0 && (
        <div className="kb-ses__work-skipped" data-testid="work-skipped">
          {work.skipped.map((s) => `${s.detail} (${s.reason})`).join(" · ")}
        </div>
      )}
    </div>
  );
}

function WorkGroupSection({ group }: { group: WorkGroupOut }) {
  const caption = WORK_TERM_CAPTIONS[group.term] ?? group.term;
  const first = group.members[0];
  const more = group.members_total - group.members.length;
  return (
    <section className="kb-ses__work-group" data-testid="work-group">
      <h3 className="kb-ses__work-head">
        <span className="kb-ses__work-title" title={group.key}>
          {first?.title ?? first?.session_id ?? group.key}
        </span>
        <span className="kb-ses__work-meta">
          {caption} · {group.counts.logical_sessions}{" "}
          {group.counts.logical_sessions === 1 ? "session" : "sessions"} ·{" "}
          {group.counts.subagents} {group.counts.subagents === 1 ? "subagent" : "subagents"}
        </span>
      </h3>
      <ul className="kb-ses__work-members">
        {group.members.map((m) => (
          <li key={`${m.kb}:${m.session_id}`}>
            <Link to={`/sessions/${encodeURIComponent(m.session_id)}`}>{m.title ?? m.session_id}</Link>
          </li>
        ))}
      </ul>
      {more > 0 && <div className="kb-ses__work-more">+{more} more</div>}
    </section>
  );
}

export function SessionListRow({
  row,
  isSelected,
  onSelect,
  onPrefetch,
  onCancelPrefetch,
  presenceSet,
  now,
}: {
  row: SessionRow;
  isSelected: boolean;
  onSelect: () => void;
  onPrefetch: () => void;
  onCancelPrefetch: () => void;
  presenceSet: PresenceLiveSet;
  now: number;
}) {
  // PH2-SES-A - the phone row is its own component (the desktop tree below is untouched).
  const phone = useIsMobile();
  if (phone) {
    return (
      <SessionListRowPhone
        row={row}
        isSelected={isSelected}
        onSelect={onSelect}
        onPrefetch={onPrefetch}
        onCancelPrefetch={onCancelPrefetch}
        presenceSet={presenceSet}
        now={now}
      />
    );
  }
  // W3.C/S1 — the outcome-first row: line 2 is the session's CLOSURE
  // (`outcome`), `»`-prefixed so it reads distinctly from the pre-backfill
  // fallback (bare `first_user_prompt`, unprefixed — visible degradation,
  // never silent). The chip cluster (commits/errors/memories/subagents) +
  // the harness glyph + the `∅` husk badge are ONE vocabulary
  // (`sessionChips.ts`), shared with the gallery card (S7) and the reader
  // rail (S4).
  const preview = outcomeLine(row.outcome, row.first_user_prompt);
  const husk = substanceBadge(row.substance);
  const title = sessionRowTitle(row);
  const meta = sessionMetaParts(row);
  // OL IDEA3 — the verdict, in words, after the facts: was the code checked
  // after its last edit. Surfaced, never scored: it changes no order, no
  // filter, no colour.
  const evidence = rowEvidence(row.evidence);
  // W5/R9b/LF-1 — derived staleness/presence dot: Tier 0 is a static,
  // honestly-labelled chip; W7 upgrades to Tier 1 (writer-activity
  // EVIDENCE, `presenceSet` from `GET /api/sessions/presence`) when the
  // row's `session_id` is in the live set — ONLY Tier 1 gets the pulsing
  // dot (LF-1: "the pulse is reserved for evidence of a writer").
  const presence = sessionPresence(row, now, presenceSet);
  const mark: StateMarkState = presence.status === "live" ? "working" : presence.status === "active" ? "idle" : "ended";
  return (
    <li
      className={`kb-ses__row${isSelected ? " is-selected" : ""}${husk ? " kb-ses__row--husk" : ""}`}
      data-testid="session-row"
      data-session-id={row.session_id}
      onMouseEnter={onPrefetch}
      onMouseLeave={onCancelPrefetch}
    >
      <button
        type="button"
        className="kb-ses__row-btn"
        onClick={onSelect}
        aria-pressed={isSelected}
      >
        {/* OL R4 — a worklog row: title + time, the closure (muted), then ONE
            quiet facts line. The chip vocabulary (sessionChips.ts) lives on
            in the inspector and the gallery card; the row spells its facts. */}
        <span className="kb-ses__row-line1">
          <span
            className={`kb-ses__row-name${title.isPromptFallback ? " kb-ses__row-name--prompt" : ""}`}
            title={row.first_user_prompt}
          >
            {title.text}
          </span>
          <span className="kb-ses__row-chips">
            {husk && (
              <span title="trivial capture — no real content" className="kb-ses__row-husk-badge">
                {husk}
              </span>
            )}
            {/* A4 — collapsed tree readout: the A3 child count, linking to
                the session page's children section. Nothing for 0. Rows with
                an unresolved parent stay visible (the server's collapsed
                default hides children, never orphans). */}
            {row.child_count > 0 && (
              <Link
                to={`/sessions/${encodeURIComponent(row.session_id)}#sec-children`}
                className="kb-ses__row-subagents"
                data-testid="session-subagents-chip"
                title="open this session's subagents"
                // The chip lives inside the row <button>: stop the click
                // from bubbling into onSelect (`?focus=`), which would
                // race this Link's jump to the session page.
                onClick={(e) => e.stopPropagation()}
              >
                +{row.child_count} subagents
              </Link>
            )}
            {/* DK-SESS-A - the presence is a StateMark (a shape, never colour alone): live is `working`,
                recently captured `idle`, older `ended`, the same mapping the phone row uses. Only a live row
                pulses (LF-1: the pulse is reserved for evidence of a writer; the mark's `working` core is the
                one that breathes). */}
            <span
              className="kb-ses__row-presence-mark"
              title={presence.copy}
              data-testid="session-presence-chip"
              data-presence-status={presence.status}
            >
              <StateMark state={mark} />
            </span>
            {/* LF-2 - Follow: a link to the session artifact with ?follow=1. Revealed on row hover, focus-within
                and the cursor row (always visible on a coarse pointer); it stays in the DOM and in the tab order
                at rest. The click must not also select the row. */}
            {presence.status === "live" && (
              <Link
                to={artifactHref(row.kb, row.source_relative, { follow: true })}
                className="kb-ses__row-presence-link kb-ses__row-follow"
                data-testid="session-live-badge-link"
                aria-label="follow live session"
                title="follow live session"
                onClick={(e) => e.stopPropagation()}
              >
                <Icon.Eye aria-hidden="true" />
              </Link>
            )}
          </span>
          <span className="kb-ses__row-time">{formatStarted(row.started_at)}</span>
        </span>
        {/* When the title already IS the opening prompt, repeating it as the
            second line says nothing; only a real closure earns line 2. */}
        {preview && (preview.isOutcome || !title.isPromptFallback) && (
          <span className="kb-ses__row-preview">
            {preview.isOutcome && <span className="kb-ses__row-outcome-mark">» </span>}
            {preview.text}
          </span>
        )}
        {(meta.length > 0 || evidence) && (
          <span className="kb-ses__row-stats" title={row.cwd ?? row.kb}>
            {meta.join(" · ")}
            {evidence && (
              <>
                {meta.length > 0 ? " · " : ""}
                <span
                  data-testid="session-row-evidence"
                  data-verdict={evidence.verdict}
                  title={evidence.title}
                >
                  {evidence.phrase}
                </span>
              </>
            )}
          </span>
        )}
      </button>
      {/* HUBHOST — a door into the hub's launcher (a link, never a launch). It
          is a sibling of the select button, so a click never selects the row. */}
      <ContinueInTerminal
        sessionId={row.session_id}
        harness={row.harness}
        cwd={row.cwd}
        className="kb-ses__row-continue"
        onClick={(e) => e.stopPropagation()}
      />
    </li>
  );
}


// PH2-SES-A - the phone worklog row. Line 1: name, the presence `StateMark` (live -> working, recently
// captured -> idle, older -> ended; derived from the same `sessionPresence()` the desktop dot uses) and the
// relative time. Line 2: one muted mono facts line (evidence stays surfaced, never a sort or filter term, #11).
// The subagents count, the live-follow door and "Continue in terminal" are SIBLING 44 px cells of the select
// button (never a link inside the button), so a tap on one never selects the row.
function SessionListRowPhone({
  row,
  isSelected,
  onSelect,
  onPrefetch,
  onCancelPrefetch,
  presenceSet,
  now,
}: {
  row: SessionRow;
  isSelected: boolean;
  onSelect: () => void;
  onPrefetch: () => void;
  onCancelPrefetch: () => void;
  presenceSet: PresenceLiveSet;
  now: number;
}) {
  const husk = substanceBadge(row.substance);
  const title = sessionRowTitle(row);
  const meta = sessionMetaParts(row);
  const evidence = rowEvidence(row.evidence);
  const presence = sessionPresence(row, now, presenceSet);
  const mark: StateMarkState =
    presence.status === "live" ? "working" : presence.status === "active" ? "idle" : "ended";
  const canContinue = useContinueEligible({
    session_id: row.session_id,
    harness: row.harness,
    cwd: row.cwd ?? undefined,
  });
  return (
    <li
      className={`kb-ses__row kb-ses__row--phone${isSelected ? " is-selected" : ""}${husk ? " kb-ses__row--husk" : ""}`}
      data-testid="session-row"
      data-session-id={row.session_id}
      onMouseEnter={onPrefetch}
      onMouseLeave={onCancelPrefetch}
    >
      <button type="button" className="kb-ses__row-btn" onClick={onSelect} aria-pressed={isSelected}>
        <span className="kb-ses__row-line1">
          <span
            className={`kb-ses__row-name${title.isPromptFallback ? " kb-ses__row-name--prompt" : ""}`}
            title={row.first_user_prompt}
          >
            {title.text}
          </span>
          {husk && (
            <span title="trivial capture — no real content" className="kb-ses__row-husk-badge">
              {husk}
            </span>
          )}
          <span
            className="kb-ses__row-presence-mark"
            title={presence.copy}
            data-testid="session-presence-chip"
            data-presence-status={presence.status}
          >
            <StateMark state={mark} />
          </span>
          <span className="kb-ses__row-time">{formatStarted(row.started_at)}</span>
        </span>
        {(meta.length > 0 || evidence) && (
          <span className="kb-ses__row-stats" title={row.cwd ?? row.kb}>
            {meta.join(" · ")}
            {evidence && (
              <>
                {meta.length > 0 ? " · " : ""}
                <span data-testid="session-row-evidence" data-verdict={evidence.verdict} title={evidence.title}>
                  {evidence.phrase}
                </span>
              </>
            )}
          </span>
        )}
      </button>
      {row.child_count > 0 && (
        <Link
          to={`/sessions/${encodeURIComponent(row.session_id)}#sec-children`}
          className="kb-ses__row-cell kb-ses__row-subagents"
          data-testid="session-subagents-chip"
          aria-label={`${row.child_count} subagents`}
          title="open this session's subagents"
        >
          <Icon.Fork aria-hidden="true" />
          <span className="kb-ses__row-cell-count" aria-hidden="true">
            {row.child_count}
          </span>
        </Link>
      )}
      {presence.status === "live" && (
        <IconLink
          to={artifactHref(row.kb, row.source_relative, { follow: true })}
          className="kb-ses__row-cell kb-ses__row-presence-link"
          label="follow live session"
          icon={<Icon.Record aria-hidden="true" />}
          testId="session-live-badge-link"
        />
      )}
      {canContinue && (
        <IconLink
          to={buildHubUrl({ launch: true, resume: row.session_id })}
          className="kb-ses__row-cell kb-ses__row-continue"
          label="Continue in terminal"
          icon={<Icon.TerminalHub aria-hidden="true" />}
          testId="continue-in-terminal"
        />
      )}
    </li>
  );
}

// A4/A6 — the file-activity manifest. In-corpus files link to the artifact;
// out-of-corpus files (no kb mount) show the plain path with a copy button.
// Noise (build dirs, lockfiles) is folded behind a "show N more".
function FilesTouchedSection({
  files,
  loading,
  sessionEndedAt,
}: {
  files: SessionFileOut[];
  loading: boolean;
  // CT-F6 — the session's own end instant (`SessionRow.ended_at`, already
  // on the wire). Each in-corpus touch gets an "as it stood" link to that
  // artifact AT this moment, so a session's file list reads as the corpus
  // looked WHEN the session closed rather than as it looks today. 0 for a
  // degenerate/crashed capture — no link is offered rather than a link to
  // the epoch.
  sessionEndedAt: number;
}) {
  const edited = files.filter((f) => f.action !== "read");
  const read = files.filter((f) => f.action === "read");
  // CT-B3 — every in-corpus touch pivots into the gallery via the shipped
  // `?ids=` atom (invariant #35); grouped by kb since a chip only links
  // into ONE corpus (one per kb when a session spans more than one).
  const pivotGroups = groupIdsByKb(
    files
      .filter((f) => f.in_corpus && f.kb && f.target_artifact_id)
      .map((f) => ({ kb: f.kb as string, id: f.target_artifact_id as string })),
  );
  return (
    <section className="kb-ses__ins-section">
      <h3>Files touched</h3>
      {loading && <p className="kb-ses__ins-loading">loading…</p>}
      {!loading && files.length === 0 && (
        <p className="kb-ses__ins-empty">
          none — this session didn't read or edit any files
        </p>
      )}
      {!loading && pivotGroups.length > 0 && (
        <div className="kb-ses__pivot-row" data-testid="session-files-gallery-pivot">
          {pivotGroups.map((g) => (
            <IdsGalleryChip
              key={g.kb}
              kb={g.kb}
              ids={g.ids}
              label={
                pivotGroups.length > 1
                  ? `view ${g.ids.length} in ${g.kb}`
                  : `view ${g.ids.length} artifact${g.ids.length === 1 ? "" : "s"} in gallery`
              }
              testId={`session-files-gallery-chip-${g.kb}`}
            />
          ))}
        </div>
      )}
      {!loading && edited.length > 0 && (
        <>
          <p className="kb-ses__ins-grouplabel">edited / created ({edited.length})</p>
          <ul className="kb-ses__ins-list kb-ses__files">
            {edited.map((f, i) => fileItem(f, i, sessionEndedAt))}
          </ul>
        </>
      )}
      {!loading && read.length > 0 && (
        <>
          <p className="kb-ses__ins-grouplabel">read ({read.length})</p>
          <ul className="kb-ses__ins-list kb-ses__files">
            {read.map((f, i) => fileItem(f, i, sessionEndedAt))}
          </ul>
        </>
      )}
    </section>
  );
}

function fileItem(f: SessionFileOut, i: number, sessionEndedAt: number) {
  const inCorpus =
    f.in_corpus && f.kb && f.source_relative
      ? {
          kb: f.kb,
          // CT-F6 — through the ONE artifact URL builder (invariant #35's
          // one-builder rule), replacing the hand-rolled `/a/<kb>/<rel>`
          // string this used to assemble. Byte-identical output for the
          // plain case (the builder's goldens pin it), and the `?at=`
          // variant below can only exist if it goes through here.
          to: artifactHref(f.kb, f.source_relative),
          // The same artifact AT the instant the session closed: the
          // versions panel opens on the version that stood then (or says,
          // honestly, that nothing is that old).
          asOfEnd:
            sessionEndedAt > 0
              ? artifactHref(f.kb, f.source_relative, {
                  panel: "versions",
                  at: sessionEndedAt,
                })
              : null,
          label: f.title || f.basename,
        }
      : null;
  return (
    <li key={`${f.action}:${f.path}:${i}`} className="kb-ses__file">
      <span
        className={`kb-ses__file-act kb-ses__file-act--${f.action}`}
        title={f.action}
      >
        {f.action[0].toUpperCase()}
      </span>
      {inCorpus ? (
        <Link to={inCorpus.to} title={f.path}>
          {inCorpus.label}
        </Link>
      ) : (
        <code className="kb-ses__file-path" title={f.path}>
          {f.basename}
        </code>
      )}
      {/* V0026/W0.5 — this touch was recovered from a subagent's own sidecar
          transcript, not the main thread. */}
      {f.via_subagent && (
        <span
          className="kb-ses__ins-list-meta"
          title="touched by a delegated subagent, not the main thread"
        >
          subagent
        </span>
      )}
      {/* CT-F6 — LAST in the row (and `margin-left:auto`) so it's the
          rightmost affordance and never displaces the existing chrome. */}
      {inCorpus?.asOfEnd && (
        <Link
          to={inCorpus.asOfEnd}
          className="kb-ses__file-asof"
          data-testid="session-file-asof"
          title="open this artifact as it stood when the session ended — resolves to the nearest version at or before that moment"
        >
          as it stood
        </Link>
      )}
    </li>
  );
}

// S9 — the decisions log: every steering moment (AskUserQuestion answer or
// plan approval) in transcript order. Hidden when the session made none.
function DecisionsSection({
  decisions,
  loading,
  kb,
}: {
  decisions: DecisionOut[];
  loading: boolean;
  // CT-B5 — the session's OWN kb, to linkify a sha/path citation a decision's
  // prompt/answer prose might mention (e.g. "fixed in a1b2c3d") into kb-code.
  kb: string;
}) {
  // Called unconditionally before the early return below (Rules of Hooks).
  const codeUrl = useCodeUrlForKb(kb);
  if (loading || decisions.length === 0) return null;
  return (
    <section className="kb-ses__ins-section">
      <h3>Decisions · {decisions.length}</h3>
      <dl className="kb-ses__decisions">
        {decisions.map((d, i) => (
          <div key={i} className={`kb-ses__decision kb-ses__decision--${d.kind}`}>
            <dt>
              {d.kind === "plan" ? (
                "✓ plan approved"
              ) : (
                <CitationText text={d.prompt} codeUrl={codeUrl} />
              )}
            </dt>
            {d.answer && (
              <dd>
                <CitationText text={d.answer} codeUrl={codeUrl} />
              </dd>
            )}
          </div>
        ))}
      </dl>
    </section>
  );
}

// P5 — the commits this session produced. Hidden when none. FXA4: the
// prop is the minimal commit shape (kind/sha/subject) so the session page
// can pass the card's CommitItem wire (which has no `trailers`) through
// without fabricating fields; CommitOut satisfies it structurally.
export function CommitsSection({
  commits,
  loading,
}: {
  commits: Array<{ kind: string; sha?: string; subject?: string }>;
  loading: boolean;
}) {
  if (loading || commits.length === 0) return null;
  return (
    <section className="kb-ses__ins-section">
      <h3>Commits · {commits.length}</h3>
      <ul className="kb-ses__ins-list kb-ses__commits">
        {commits.map((c, i) => (
          <li key={i} className="kb-ses__commit">
            {c.sha && <code className="kb-ses__commit-sha">{c.sha}</code>}
            <span className="kb-ses__commit-kind">{c.kind}</span>
            {c.subject && (
              <span className="kb-ses__commit-subject">{c.subject}</span>
            )}
          </li>
        ))}
      </ul>
    </section>
  );
}

const RESEARCH_LABELS: Record<string, string> = {
  kb_search: "kb",
  web: "web",
  skill: "skill",
  subagent: "subagent",
  plan_span: "plan",
  artifact_open: "open",
};

// R4 — what the session researched / explored (kb & web searches, subagents,
// skills, plan spans). Hidden when empty.
function ResearchSection({
  research,
  loading,
}: {
  research: ResearchOut[];
  loading: boolean;
}) {
  if (loading || research.length === 0) return null;
  return (
    <section className="kb-ses__ins-section" data-testid="session-research">
      <h3>Research · {research.length}</h3>
      <ul className="kb-ses__ins-list kb-ses__research">
        {research.map((r, i) => (
          <li
            key={i}
            className={`kb-ses__research-row kb-ses__research-row--${r.kind}`}
          >
            <span className="kb-ses__research-kind">
              {RESEARCH_LABELS[r.kind] ?? r.kind}
            </span>
            <span className="kb-ses__research-q" title={r.query}>
              {r.query}
            </span>
          </li>
        ))}
      </ul>
    </section>
  );
}

// R5 — open review comments on the in-corpus artifacts this session touched.
// Hidden when there are none.
function SessionCommentsSection({
  comments,
  loading,
}: {
  comments: SessionCommentsResponse;
  loading: boolean;
}) {
  if (loading || comments.total === 0) return null;
  return (
    <section className="kb-ses__ins-section" data-testid="session-comments">
      <h3>Open comments · {comments.total}</h3>
      {comments.artifacts.map((a) => (
        <div key={`${a.kb}:${a.artifact_id}`} className="kb-ses__cmt-group">
          <span className="kb-ses__cmt-artifact" title={a.title}>
            {a.title} <span className="kb-ses__cmt-act">{a.action}</span>
          </span>
          <ul className="kb-ses__ins-list">
            {a.comments.map((c) => (
              <li key={c.comment_id} className="kb-ses__cmt">
                <span className="kb-ses__cmt-author">{c.author}</span>
                <span className="kb-ses__cmt-body">{c.body}</span>
                {c.file_label && (
                  <span className="kb-ses__cmt-file">{c.file_label}</span>
                )}
              </li>
            ))}
          </ul>
        </div>
      ))}
    </section>
  );
}

// S10 — a deterministic, LLM-free "resume context" hand-off: the goal, branch,
// edited files, decisions, and what shipped (commits), formatted as a copyable
// block so a fresh session can pick up where this one left off.
function ResumeSection({
  row,
  files,
  decisions,
  commits,
  detail,
}: {
  row: SessionRow;
  files: SessionFileOut[];
  decisions: DecisionOut[];
  commits: CommitOut[];
  detail: SessionDetail | null;
}) {
  const [copied, setCopied] = useState(false);
  const edited = files.filter((f) => f.action !== "read");
  const text = buildResume(
    row,
    edited,
    decisions,
    commits,
    resumeEvidenceLines(detail?.evidence ?? row.evidence),
  );
  const copy = () => {
    void navigator.clipboard?.writeText(text).then(
      () => {
        setCopied(true);
        setTimeout(() => setCopied(false), 1500);
      },
      () => {},
    );
  };
  return (
    <section className="kb-ses__ins-section">
      <h3>
        Resume context
        <button
          type="button"
          className="kb-ses__resume-copy"
          onClick={copy}
          data-testid="session-resume-copy"
        >
          {copied ? "copied" : "copy"}
        </button>
      </h3>
      <pre className="kb-ses__resume">{text}</pre>
    </section>
  );
}

function buildResume(
  row: SessionRow,
  edited: SessionFileOut[],
  decisions: DecisionOut[],
  commits: CommitOut[],
  evidenceLines: string[] = [],
): string {
  const lines: string[] = [];
  lines.push(`Resuming: ${sessionDisplayName(row)}`);
  if (row.first_user_prompt) lines.push(`Goal: ${row.first_user_prompt}`);
  const where = [row.cwd, row.git_branch && `branch ${row.git_branch}`]
    .filter(Boolean)
    .join(" · ");
  if (where) lines.push(where);
  if (edited.length > 0) {
    lines.push("", `Edited (${edited.length}):`);
    for (const f of edited.slice(0, 20)) lines.push(`  - ${f.path}`);
    if (edited.length > 20) lines.push(`  … ${edited.length - 20} more`);
  }
  if (decisions.length > 0) {
    lines.push("", "Decisions:");
    for (const d of decisions)
      lines.push(
        d.kind === "plan"
          ? "  - plan approved"
          : `  - ${d.prompt} → ${d.answer ?? "?"}`,
      );
  }
  if (commits.length > 0) {
    lines.push("", `Committed (${commits.length}):`);
    for (const c of commits)
      lines.push(`  - ${c.sha ?? "-------"} ${c.subject ?? c.kind}`);
  }
  // OL IDEA3 — the same two lines `kb sessions resume` prints.
  if (evidenceLines.length > 0) lines.push("", ...evidenceLines);
  return lines.join("\n");
}

// The literal terminal command to resume this session. It is server-computed
// per harness (`SessionRow.resume`, from `kb_core::sessions::resume_command`);
// the SPA never builds it. Distinct from the LLM-free "resume context" summary
// above.
export function ResumeCommand({ sessionId, resume }: { sessionId: string; resume: string }) {
  const [copied, setCopied] = useState(false);
  // DK-SESS-A - desktop: the copy button is a glyph that flips to a check (its name stays "copy" / "copied");
  // a phone keeps the word button exactly as before.
  const phone = useIsMobile();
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
    <div className="kb-ses__resume-cmd" title="resume this session in your terminal">
      {resume ? (
        <>
          <span className="kb-ses__resume-cmd-prompt">$</span>
          <code className="kb-ses__resume-cmd-text">{resume}</code>
          <button
            type="button"
            className="kb-ses__resume-copy"
            onClick={copy}
            data-testid="session-resume-cmd-copy"
            {...(phone ? {} : { "aria-label": copied ? "copied" : "copy", title: copied ? "copied" : "copy resume command" })}
          >
            {phone ? (
              copied ? "copied" : "copy"
            ) : copied ? (
              <Icon.Check aria-hidden="true" />
            ) : (
              <Icon.Copy aria-hidden="true" />
            )}
          </button>
        </>
      ) : null}
      <button
        type="button"
        className="kb-ses__resume-copy"
        onClick={() => triggerDownload(sessionExportUrl(sessionId))}
        data-testid="session-download-bundle"
        title="Download a portable .kbsession bundle — rehydrate it on another machine with `kb sessions rehydrate` to resume this session"
      >
        bundle
      </button>
    </div>
  );
}

function SessionInspector(props: {
  row: SessionRow;
  detail: ReturnType<typeof useSessionDetail>["detail"];
  memories: ReturnType<typeof useSessionDetail>["memories"];
  recalls: ReturnType<typeof useSessionDetail>["recalls"];
  readings: ReturnType<typeof useSessionDetail>["readings"];
  files: ReturnType<typeof useSessionDetail>["files"];
  decisions: ReturnType<typeof useSessionDetail>["decisions"];
  commits: ReturnType<typeof useSessionDetail>["commits"];
  research: ReturnType<typeof useSessionDetail>["research"];
  comments: ReturnType<typeof useSessionDetail>["comments"];
  loading: boolean;
  // S2 — mobile bottom-sheet mode (the v0.23 asSheet precedent). `false`/
  // absent (desktop) keeps the exact pre-W3 DOM (plain `<div>`, no dialog
  // semantics) — e2e at 1280×720 sees a byte-identical tree.
  asSheet?: boolean;
  onMobileClose?: () => void;
}) {
  const {
    row,
    detail,
    memories,
    recalls,
    readings,
    files,
    decisions,
    commits,
    research,
    comments,
    loading,
    asSheet = false,
    onMobileClose,
  } = props;
  const location = useLocation();
  const transcriptHref = `/a/${encodeURIComponent(row.kb)}/${row.source_relative
    .split("/")
    .map(encodeURIComponent)
    .join("/")}`;
  // CT-B3 — the memories THIS session's kb-recall hook pulled in, pivoted
  // into the gallery the same way as the files-touched chip above (one
  // group per kb).
  const recallPivotGroups = groupIdsByKb(recalls.map((r) => ({ kb: r.kb, id: r.id })));

  const canContinue = useContinueEligible({
    session_id: row.session_id,
    harness: row.harness,
    cwd: row.cwd ?? undefined,
  });

  // PH2-SES-A - the sheet's own head and action cells (phone). `@kb/ui/Sheet` is the dialog (it carries the
  // role, the id and the accessible name), so the root is a plain div; the desktop tree is exactly as before.
  const phoneHead = (
    <>
      <header className="kb-ses__ins-head kb-ses__ins-head--sheet">
        <div className="kb-ses__ins-titlerow">
          <h2>{sessionDisplayName(row)}</h2>
          {onMobileClose && (
            <IconBtn
              label="close session details"
              icon={<Icon.X aria-hidden="true" />}
              testId="session-sheet-close"
              className="kb-ses__ins-close"
              onClick={onMobileClose}
            />
          )}
        </div>
        <p className="kb-ses__ins-facts" title={row.cwd ?? row.folder ?? row.kb}>
          {[
            formatStarted(row.started_at),
            `${row.message_count} messages`,
            row.files_edited_count > 0 ? `${row.files_edited_count} edited` : null,
            row.memory_count > 0 ? `${row.memory_count} memories` : null,
            row.tool_calls > 0 ? `${row.tool_calls} tools` : null,
            row.token_total > 0 ? `${formatTokens(row.token_total)} tok` : null,
            row.model || null,
          ]
            .filter(Boolean)
            .join(" · ")}
          {row.error_count > 0 && (
            <span className="kb-ses__ins-errors">
              {" · "}
              {row.error_count} error{row.error_count === 1 ? "" : "s"}
            </span>
          )}
        </p>
        {row.subagent_count > 0 && (
          <p className="kb-ses__ins-subagents">
            {`subagents: ${row.subagent_count} agent${row.subagent_count === 1 ? "" : "s"} · ${formatTokens(row.subagent_tokens)} tok · ${row.subagent_tool_calls} tools · ${row.subagent_files_edited} edited`}
            {row.subagent_launched_unstatted > 0 && (
              <span title="some delegated subagents produced no sidecar stats — they ran but reported no numbers">
                {" · +unstatted"}
              </span>
            )}
          </p>
        )}
      </header>
      <div className="kb-ses__ins-actions kb-ses__ins-actions--cells">
        <IconLink
          to={transcriptHref}
          className="kb-ses__ins-cell"
          label="open transcript"
          icon={<Icon.File aria-hidden="true" />}
          testId="session-open-transcript"
        />
        <IconLink
          to={replayUrl(row.kb, row.session_id)}
          className="kb-ses__ins-cell kb-ses__ins-actions-replay"
          label="replay this session"
          icon={<Icon.Play aria-hidden="true" />}
          testId="session-replay-link"
        />
        <IconLink
          to={`/sessions/${encodeURIComponent(row.session_id)}`}
          state={{ from: location.pathname + location.search }}
          className="kb-ses__ins-cell kb-ses__ins-actions-page"
          label="open page"
          icon={<Icon.OpenInReader aria-hidden="true" />}
          testId="session-open-page"
        />
        <CopySessionIdButton sessionId={row.session_id} />
        {canContinue && (
          <IconLink
            to={buildHubUrl({ launch: true, resume: row.session_id })}
            className="kb-ses__ins-cell"
            label="Continue in terminal"
            icon={<Icon.TerminalHub aria-hidden="true" />}
            testId="session-sheet-terminal"
          />
        )}
        {row.memory_count > 0 && (
          <Link to={`/memory?session=${encodeURIComponent(row.session_id)}`} className="kb-ses__ins-actions-mem">
            view in /memory →
          </Link>
        )}
      </div>
    </>
  );

  return (
    <div className={`kb-ses__inspector${asSheet ? " kb-ses__inspector--sheet" : ""}`}>
      {asSheet ? (
        phoneHead
      ) : (
        <>
      <header className="kb-ses__ins-head">
        <h2>{sessionDisplayName(row)}</h2>
        <p className="kb-ses__ins-sub">
          {formatStarted(row.started_at)} · {row.message_count} messages
          {row.files_edited_count > 0 &&
            ` · ${row.files_edited_count} edited`}
          {row.memory_count > 0 && ` · ${row.memory_count} memories`}
          {row.tool_calls > 0 && ` · ${row.tool_calls} tools`}
          {row.token_total > 0 && ` · ${formatTokens(row.token_total)} tok`}
          {row.error_count > 0 && (
            <span className="kb-ses__ins-errors">
              {" · "}
              {row.error_count} error{row.error_count === 1 ? "" : "s"}
            </span>
          )}
          {row.model && ` · ${row.model}`}
        </p>
        {/* CT-A7 — the detail-panel peer of the CLI's `subagents N agent(s)
            · X tok · Y tools · Z edited` line (kb-cli's commands/sessions.rs
            `sessions show`); the row list only ever surfaced the bare ⚑
            badge (sessionChips.ts), never the aggregate numbers already on
            the wire. */}
        {row.subagent_count > 0 && (
          <p className="kb-ses__ins-subagents">
            {`subagents: ${row.subagent_count} agent${row.subagent_count === 1 ? "" : "s"} · ${formatTokens(row.subagent_tokens)} tok · ${row.subagent_tool_calls} tools · ${row.subagent_files_edited} edited`}
            {row.subagent_launched_unstatted > 0 && (
              <span title="some delegated subagents produced no sidecar stats — they ran but reported no numbers">
                {" · +unstatted"}
              </span>
            )}
          </p>
        )}
        <p className="kb-ses__ins-sid">
          <code>{row.session_id}</code> · <span>{row.kb}</span>
          {row.folder && (
            <>
              {" · "}
              <span title={row.cwd ?? row.folder}>{row.folder}</span>
            </>
          )}
        </p>
      </header>
      {/* DK-SESS-A - the desktop action strip: ghost icon cells (each keeps its name and testid), "open page" keeps
          its word. W3.R-c: replay is the same session under a playhead, with the artifact that was in play beside
          it; the transcript is the raw capture. A4: the per-session page at `/sessions/:sid`; the `from` state
          carries the originating list URL so the page's back link returns here. */}
      <div className="kb-ses__ins-actions kb-ses__ins-actions--desk">
        <IconLink
          to={transcriptHref}
          className="kb-ses__ins-dcell"
          label="open transcript"
          icon={<Icon.File aria-hidden="true" />}
          testId="session-open-transcript"
        />
        <IconLink
          to={replayUrl(row.kb, row.session_id)}
          className="kb-ses__ins-dcell kb-ses__ins-actions-replay"
          label="replay this session"
          icon={<Icon.Play aria-hidden="true" />}
          testId="session-replay-link"
        />
        <IconLink
          to={`/sessions/${encodeURIComponent(row.session_id)}`}
          state={{ from: location.pathname + location.search }}
          className="kb-ses__ins-dcell kb-ses__ins-actions-page"
          label="open page"
          icon={
            <>
              <Icon.OpenInReader aria-hidden="true" />
              <span className="kb-ses__ins-dcell-word" aria-hidden="true">
                open page
              </span>
            </>
          }
          testId="session-open-page"
        />
        <CopySessionIdButton sessionId={row.session_id} />
        {row.memory_count > 0 && (
          <Link
            to={`/memory?session=${encodeURIComponent(row.session_id)}`}
            className="kb-ses__ins-actions-mem"
          >
            view in /memory →
          </Link>
        )}
      </div>
        </>
      )}

      {/* The per-harness resume command (server-computed `resume`). */}
      <ResumeCommand sessionId={row.session_id} resume={row.resume} />
      <HandoffPanel key={row.session_id} sessionId={row.session_id} harness={row.harness} />

      {/* W3.C/S1/S2 — the outcome block: the session's CLOSURE (the S3
          SessionContextCard's peer). Deviation from S2's literal
          mobile-only-reorder spec: rendered in the SAME position on both
          desktop and mobile (right after the actions/resume block, before
          the stacked sections) rather than only-mobile-first — the closure
          reads as valuable enough to lead with everywhere, and a single
          render path is one fewer thing to drift; see the W3 build report. */}
      <OutcomeSection outcome={row.outcome} />

      <ChecksSection row={row} detail={detail} />

      <section className="kb-ses__ins-section">
        <h3>Memories produced</h3>
        {loading && <p className="kb-ses__ins-loading">loading…</p>}
        {!loading && memories.length === 0 && (
          <p className="kb-ses__ins-empty">
            none — this session didn't produce any agent-curated memories
          </p>
        )}
        {!loading && memories.length > 0 && (
          <ul className="kb-ses__ins-list">
            {memories.map((m) => (
              <li key={`${m.kb}:${m.id}`}>
                <Link
                  to={`/a/${encodeURIComponent(m.kb)}/${m.source_relative
                    .split("/")
                    .map(encodeURIComponent)
                    .join("/")}`}
                >
                  {m.title || m.id}
                </Link>
                <span className="kb-ses__ins-list-meta">{m.kb}</span>
              </li>
            ))}
          </ul>
        )}
      </section>

      {/* MI-W4.2c — the PULL side of "Memories produced" above: what this
          session's kb-recall hook actually injected. The write side and
          the pull side of one conversation, finally together. */}
      <section className="kb-ses__ins-section">
        <h3>Memories recalled</h3>
        {loading && <p className="kb-ses__ins-loading">loading…</p>}
        {!loading && recalls.length === 0 && (
          <p className="kb-ses__ins-empty">
            none — the kb-recall hook never injected anything into this
            session
          </p>
        )}
        {!loading && recallPivotGroups.length > 0 && (
          <div className="kb-ses__pivot-row" data-testid="session-recalls-gallery-pivot">
            {recallPivotGroups.map((g) => (
              <IdsGalleryChip
                key={g.kb}
                kb={g.kb}
                ids={g.ids}
                label={
                  recallPivotGroups.length > 1
                    ? `view ${g.ids.length} in ${g.kb}`
                    : `view ${g.ids.length} artifact${g.ids.length === 1 ? "" : "s"} in gallery`
                }
                testId={`session-recalls-gallery-chip-${g.kb}`}
              />
            ))}
          </div>
        )}
        {!loading && recalls.length > 0 && (
          <ul className="kb-ses__ins-list" data-testid="session-recalls-list">
            {recalls.map((r, i) => (
              <li key={`${r.kb}:${r.id}:${i}`}>
                {r.source_relative ? (
                  <Link
                    to={`/a/${encodeURIComponent(r.kb)}/${r.source_relative
                      .split("/")
                      .map(encodeURIComponent)
                      .join("/")}`}
                  >
                    {r.title || r.id}
                  </Link>
                ) : (
                  <span title="this memory no longer resolves">{r.title || r.id}</span>
                )}
                <span className="kb-ses__ins-list-meta">{r.kb}</span>
              </li>
            ))}
          </ul>
        )}
      </section>

      {/* S9 — the decisions log: every steering moment (AskUserQuestion
          answer / plan approval) in order. */}
      <DecisionsSection decisions={decisions} loading={loading} kb={row.kb} />

      {/* P5 — the commits this session produced ("what shipped"). */}
      <CommitsSection commits={commits} loading={loading} />
      <ResearchSection research={research} loading={loading} />
      <SessionCommentsSection comments={comments} loading={loading} />

      {/* A4/A6 — the file-activity manifest: edited/created files first
          (linked when in a corpus), then reads, then out-of-corpus paths. */}
      <FilesTouchedSection
        files={files}
        loading={loading}
        sessionEndedAt={row.ended_at}
      />

      {/* S10 — a deterministic "resume context" hand-off (LLM-free). */}
      <ResumeSection
        row={row}
        files={files}
        decisions={decisions}
        commits={commits}
        detail={detail}
      />

      <section className="kb-ses__ins-section">
        <h3>Read during session</h3>
        {loading && <p className="kb-ses__ins-loading">loading…</p>}
        {!loading && readings.length === 0 && (
          <p className="kb-ses__ins-empty">
            none — nothing was opened in the reader during this window
          </p>
        )}
        {!loading && readings.length > 0 && (
          <ul className="kb-ses__ins-list">
            {readings.map((r) => (
              <li key={`${r.kb}:${r.artifact_id}`}>
                {r.source_relative ? (
                  <Link
                    to={`/a/${encodeURIComponent(r.kb)}/${r.source_relative
                      .split("/")
                      .map(encodeURIComponent)
                      .join("/")}`}
                  >
                    {r.title || r.artifact_id}
                  </Link>
                ) : (
                  <code>{r.artifact_id}</code>
                )}
                <span className="kb-ses__ins-list-meta">
                  {r.read_pct != null ? `${r.read_pct}%` : "—"}
                </span>
              </li>
            ))}
          </ul>
        )}
      </section>

      {detail?.memory_ids && detail.memory_ids.length > memories.length && (
        <p className="kb-ses__ins-note">
          (showing top {memories.length} of {detail.memory_ids.length})
        </p>
      )}
    </div>
  );
}

// PH2-SES-A - the sheet's copy cell: the session id (what `claude -r` and the CLI take), one icon for what
// used to be the sid-and-kb line. The glyph flips to a check for a moment, as the resume copy buttons do.
function CopySessionIdButton({ sessionId }: { sessionId: string }) {
  const [copied, setCopied] = useState(false);
  return (
    <IconBtn
      label={copied ? "copied" : "copy session id"}
      titleText={sessionId}
      icon={copied ? <Icon.Check aria-hidden="true" /> : <Icon.Copy aria-hidden="true" />}
      className="kb-ses__ins-cell"
      testId="session-copy-id"
      onClick={() => {
        void navigator.clipboard?.writeText(sessionId).then(
          () => {
            setCopied(true);
            setTimeout(() => setCopied(false), 1500);
          },
          () => {},
        );
      }}
    />
  );
}

// W3.C/S1 — the outcome block: the session's CLOSURE, full 240-char server
// preview (the `SessionOut.outcome` wire field — the peer of
// `first_user_prompt`). Hidden when absent (a pre-backfill row, or a husk
// with no closing prose) — the row-level `»`-prefixed preview already
// degrades visibly in that case.
function OutcomeSection({ outcome }: { outcome: string | null | undefined }) {
  if (!outcome || !outcome.trim()) return null;
  return (
    <section className="kb-ses__ins-section kb-ses__ins-outcome" data-testid="session-outcome">
      <h3>Outcome</h3>
      <p className="kb-ses__ins-outcome-text">{outcome}</p>
    </section>
  );
}

// OL IDEA3 — the session evidence card: was the code checked after it was
// last edited. The sentence and every per-check line are the SERVER's
// (`kb_core::sessions::checks`); this section lays them out and adds the
// captions that say what the evidence can and cannot see. Surfaced, never
// scored: it reorders and filters nothing.
export function ChecksSection({
  row,
  detail,
}: {
  row: SessionRow;
  detail: SessionDetail | null;
}) {
  const ev = detail?.evidence ?? row.evidence;
  // An older daemon sends no evidence: say nothing rather than guess.
  if (!ev) return null;
  const checks = detail?.checks ?? [];
  const notNamed = notNamedLine(detail?.unnamed_edits, detail?.unnamed_edits_total);
  const segment = segmentCaption(row.segment_idx, row.segment_count);
  const lead =
    ev.verdict === "not_extracted"
      ? NOT_EXTRACTED_LINE
      : ev.verdict === "no_edits"
        ? NO_EDITS_LINE
        : ev.phrase;
  return (
    <section className="kb-ses__ins-section" data-testid="session-checks">
      <h3>Checks</h3>
      {lead && (
        <p className="kb-ses__ins-outcome-text" data-testid="session-checks-phrase">
          {lead}
        </p>
      )}
      {checks.length > 0 && (
        <ul className="kb-ses__ins-list">
          {checks.map((c, i) => (
            <li key={`${i}:${c.cmd}`} data-testid="session-check" data-outcome={c.outcome}>
              <span>{c.text}</span> · <span>{c.label}</span> · <code>{c.cmd}</code>
              {c.at ? ` · ${formatStarted(c.at)}` : ""}
              {checkWhen(c) ? ` · ${checkWhen(c)}` : ""}
            </li>
          ))}
        </ul>
      )}
      {notNamed && (
        <p className="kb-ses__ins-empty" data-testid="session-checks-not-named">
          {notNamed}
        </p>
      )}
      {ev.uncommitted && (
        <p className="kb-ses__ins-empty" data-testid="session-checks-uncommitted">
          {UNCOMMITTED_LINE}
        </p>
      )}
      {segment && (
        <p className="kb-ses__ins-empty" data-testid="session-checks-segment">
          {segment}
        </p>
      )}
      <p className="kb-ses__ins-empty" data-testid="session-checks-caption">
        {CHECKS_CAPTION}
        {ignoredEditsNote(ev.edits_ignored)}
      </p>
    </section>
  );
}

function formatStarted(unix: number): string {
  if (!unix) return "—";
  const d = new Date(unix * 1000);
  return d.toLocaleString(undefined, {
    month: "short",
    day: "numeric",
    hour: "2-digit",
    minute: "2-digit",
  });
}

// P6 — "Jun 12 – Jun 25" project span; a single day collapses to one date.
function projectSpan(earliest: number, latest: number): string {
  const fmt = (u: number) =>
    new Date(u * 1000).toLocaleDateString(undefined, {
      month: "short",
      day: "numeric",
    });
  if (!earliest || earliest === latest) return fmt(latest);
  return `${fmt(earliest)} – ${fmt(latest)}`;
}

function formatTokens(n: number): string {
  if (n >= 1_000_000) return `${(n / 1_000_000).toFixed(1)}M`;
  if (n >= 1_000) return `${Math.round(n / 1_000)}k`;
  return String(n);
}
