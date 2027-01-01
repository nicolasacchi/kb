import { lazy, Suspense, useEffect, useMemo, useRef, useState, type ReactNode } from "react";
import {
  Navigate,
  Route,
  Routes,
  useLocation,
  useSearchParams,
} from "react-router-dom";
import Header from "./components/chrome/Header";
import { StatusBarProvider } from "./components/chrome/DaemonStatus";
import NavSheet from "./components/chrome/NavSheet";
import NavList from "./components/chrome/NavList";
import { NavPanelHost, type NavPanel } from "./components/chrome/NavPanels";
import BottomTabBar from "./components/chrome/BottomTabBar";
import DaemonDownBanner from "./components/chrome/DaemonDownBanner";
import NewBuildNotice from "./components/chrome/NewBuildNotice";
import PageCounter from "./components/chrome/PageCounter";
import ProjectHereKeeper from "./components/chrome/ProjectHereKeeper";
import WindowEntry from "./components/WindowEntry";
import HotkeyRoot from "./components/chrome/HotkeyRoot";
import { useIsMobile } from "./hooks/useIsMobile";
import Cmdk from "./components/Cmdk";
import { LibraryPlaceholder } from "./components/LibraryPlaceholders";
import NotFound from "./components/NotFound";
import CaptureSheet from "./components/CaptureSheet";
import Toasts from "./components/Toasts";
import NotifyHost from "./terminal/notify/NotifyHost";
import PushHost from "./terminal/push/PushHost";
import { PulseHost } from "./terminal/pulse/PulseHost";
import { SeenMarks } from "./terminal/review/SeenMarks";
import { LookedSync } from "./terminal/LookedSync";
import { ScopeKeeper } from "./terminal/hub/ScopeKeeper";
import { keepScope } from "./terminal/hub/scopeHere";
import { PeekHost } from "./terminal/peek";
import { termPageCode } from "./terminal/termCode";
import ConfirmProvider from "./components/ConfirmProvider";
import ErrorBoundary from "./components/ErrorBoundary";
import HostBoundary from "./components/HostBoundary";
import { DegradedHeader, DegradedSheet, DegradedTabBar } from "./components/degraded";
import SafeModeStrip from "./components/SafeModeStrip";
import { useDegradedHosts } from "./lib/degradedHosts";
import { isSafeMode } from "./lib/safeMode";
import { useIdentity } from "./hooks/useArtifactHost";
import { useDocumentKb } from "./hooks/useDocumentKb";
import { useRememberedCorpus } from "./hooks/useRememberedCorpus";
import { verifyAgainstIdentity } from "./lib/artifactHost";
import { parseCapturedParam } from "./lib/capturedParam";
import { toast } from "./lib/toast";
import TermRedirect from "./components/TermRedirect";

// Route views are code-split (React.lazy): each loads its own chunk on first
// navigation, so CodeMirror (detail/notes editors), the markdown renderer, and
// the atlas canvas stay out of the initial paint. The shell/chrome imported
// above stays eager — it owns the SSE/Cmdk wiring that must not flash
// (architecture invariant §24).
const Gallery = lazy(() => import("./routes/gallery"));
const Detail = lazy(() => import("./routes/detail"));
const Settings = lazy(() => import("./routes/settings"));
const AnchorsRoute = lazy(() => import("./routes/anchors"));
const Memory = lazy(() => import("./routes/memory"));
const ListsRoute = lazy(() => import("./routes/lists"));
const ListDetailRoute = lazy(() => import("./routes/listDetail"));
const BoardRoute = lazy(() => import("./routes/board"));
const WorklogRoute = lazy(() => import("./routes/worklog"));
const SessionPageRoute = lazy(() => import("./routes/sessionPage"));
// DISP14 — the Dispatch board (who told which session to do what).
const DispatchBoardRoute = lazy(() => import("./routes/dispatchBoard"));
// GSPA1 — the Guests board (keys, what they reached, what left, and pause).
const GuestsRoute = lazy(() => import("./routes/guests"));
// BSHELL — the terminal's own page; xterm stays behind TerminalPanel.lazy.
const TermPageRoute = lazy(termPageCode.forLazy);
// HUBDOOR — the Terminals hub list page and the legacy /term/:id redirect.
const TerminalsPageRoute = lazy(() => import("./routes/terminalsPage"));
// The terminals that finished a turn, one card under the other.
const TerminalsReviewRoute = lazy(() => import("./routes/terminalsReview"));
// The answers of several terminals to one question, next to each other.
const TerminalsCompareRoute = lazy(() => import("./routes/terminalsCompare"));
// What was proposed for each project, to start with one press.
const TerminalsIdeasRoute = lazy(() => import("./routes/terminalsIdeas"));
// What switching the machine off would cost, one row for each terminal.
const TerminalsBeforeOffRoute = lazy(() => import("./routes/terminalsBeforeOff"));
// SHAREFILES — confirm + send files picked on the phone into a terminal upload.
const UploadFileRoute = lazy(() => import("./routes/uploadFile"));
const NotesRoute = lazy(() => import("./routes/notes"));
const SearchRoute = lazy(() => import("./routes/search"));
const InboxRoute = lazy(() => import("./routes/inbox"));
// SL4 — the slate list and the board. Lazy like every other route: the
// board pulls the markdown pipeline and the composer's CM6 editor, and
// nobody who is not looking at a slate should pay for either.
const SlatesRoute = lazy(() => import("./routes/slates"));
const SlateBoardRoute = lazy(() => import("./routes/slateBoard"));
// W3.R-c — the session-replay reader. Its own route (NOT a 7th inspector
// sub-tab: invariant #30 pins that rail at 6), lazy like every other, so its
// chunk + `styles/replay.css` only ship when a replay is opened.
const ReplayRoute = lazy(() => import("./routes/replay"));
// Unit 2 — the desk radiator: a full-screen, low-chrome ambient display for
// a spare monitor. Lazy like every other route, so its chunk (and
// `styles/ambient.css`) only ships to someone who opens it.
const AmbientRoute = lazy(() => import("./routes/ambient"));
// v0.40 TN — the private-comment browser. Lazy like every other route; its
// chunk + `styles/reviewNotes.css` (imported by the route itself, like
// ambient's) only ship when someone opens their notes. NOT the /notes route
// below: that one lists kb Markdown note artifacts (`kb_core::notes`); this
// one lists private comments in `.review/*.json`.
const ReviewNotesRoute = lazy(() => import("./routes/reviewNotes"));

// SPA shell: the bar over the routed view, which has the whole width. What a
// page needs beside its content (filters, a rail) is the page's own.
export default function App() {
  const [cmdkOpen, setCmdkOpen] = useState(false);
  const [drawerOpen, setDrawerOpen] = useState(false);
  // PH2SHELLA - the panel (saved queries, icon guide, daemon status) that has
  // REPLACED the NavSheet; null when none. Modal sheets are mutually exclusive.
  const [navPanel, setNavPanel] = useState<NavPanel | null>(null);
  const [captureOpen, setCaptureOpen] = useState(false);
  const [params] = useSearchParams();
  // The command palette searches the documents: the corpus the user is in, or,
  // with a memory or a session open, the document corpus used last. Memories
  // and sessions have their own groups there.
  const documentKb = useDocumentKb() ?? undefined;
  const loc = useLocation();
  // Before anything here makes a link: what this tab is about goes along in every address of a terminal.
  keepScope(loc.pathname, loc.search);
  const isMobile = useIsMobile();

  // Remember the corpus the user chose, and open it again on a bare "/".
  useRememberedCorpus();
  // Detail (/a/:kb/*) has bars of its own: no tab bar there.
  const isDetail = loc.pathname.startsWith("/a/");

  // Close the mobile drawer when the route changes. Keyed on pathname ONLY —
  // a nav row also closes it via onNavigate.
  useEffect(() => {
    setDrawerOpen(false);
    setNavPanel(null);
  }, [loc.pathname]);
  useEffect(() => {
    if (!isMobile) {
      setDrawerOpen(false);
      setNavPanel(null);
    }
  }, [isMobile]);

  // Cross-check the window.location-derived artifact host suffix against
  // the daemon's authoritative /api/identity. Mismatches mean a
  // mis-wired reverse proxy (artifact iframes will 404); surface them
  // non-fatally on the bottom-right status pill (hover/click to read the
  // detail) rather than a full-width banner — the heuristic stays the
  // runtime source of truth (see lib/artifactHost.ts).
  const identity = useIdentity();
  const [identityWarnings, setIdentityWarnings] = useState<string[]>([]);
  // BPH-A1: a region that threw (HostBoundary) joins the same list, so the Header status
  // popover, the phone tab bar's More mark and the NavSheet status row all say so. The phone
  // has no floating pill; its NavSheet row + the one-shot toast are the visible places.
  const degradedHosts = useDegradedHosts();
  const warnings = useMemo(() => [...identityWarnings, ...degradedHosts], [identityWarnings, degradedHosts]);
  // BPH-A1: safe mode skips the optional app-wide hosts (see lib/safeMode.ts).
  const safe = isSafeMode();
  useEffect(() => {
    if (!identity) return;
    const w = verifyAgainstIdentity(identity);
    setIdentityWarnings(w);
    for (const msg of w) console.warn(`[kb] ${msg}`);
  }, [identity]);

  useEffect(() => {
    function onKey(e: KeyboardEvent) {
      // Open with ⌘K / Ctrl+K. Don't intercept inside text inputs unless
      // the modal is the input — `setCmdkOpen` is fine since the modal
      // owns its own focus once mounted.
      if (e.key === "k" && (e.metaKey || e.ctrlKey)) {
        e.preventDefault();
        setCmdkOpen(true);
      }
    }
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, []);

  // U4 — CaptureSheet is mounted once here (like Cmdk/Toasts), not
  // per-route, so both entry points (the Cmdk command + the drawer row)
  // reach it via the same CustomEvent AddToListButton already uses for its
  // own cross-component open.
  useEffect(() => {
    const onOpen = () => setCaptureOpen(true);
    window.addEventListener("kb:capture.open", onOpen);
    return () => window.removeEventListener("kb:capture.open", onOpen);
  }, []);

  // U4/U5 — one-shot handoff for the Web Share Target redirect
  // (`routes/capture.rs`'s `POST /capture` 303s to `/?captured=<kb>:<rel>`
  // once the upload is staged; indexing is async, so there's no artifact to
  // jump to yet — just a toast). Ref-guarded so it never refires; the param
  // is dropped via a raw `history.replaceState` (the Tabs.tsx hash-cleanup
  // precedent), not `setSearchParams`, so this stays a plain URL-bar
  // cleanup independent of react-router's own location bookkeeping.
  const capturedHandledRef = useRef(false);
  useEffect(() => {
    if (capturedHandledRef.current) return;
    const ref = parseCapturedParam(params.get("captured"));
    if (!ref) return;
    capturedHandledRef.current = true;
    const name = ref.sourceRelative.split("/").pop() || ref.sourceRelative;
    toast.ok(`Captured "${name}" — indexing…`);
    const url = new URL(window.location.href);
    url.searchParams.delete("captured");
    window.history.replaceState(null, "", url.toString());
  }, [params]);

  return (
    <StatusBarProvider>
    <ConfirmProvider>
    <div className="app">
      {/* A-w3 (wave-1 wire-don't-build) — the `.skip-link` CSS existed with
          no element rendering it. First focusable node in the shell so a
          keyboard/screen-reader user can jump straight past the Header
          to the routed content (`<main id="main">`, set on every route below). */}
      <a className="skip-link" href="#main">
        Skip to content
      </a>
      {/* BPH-A1 (invariant #32): every app-wide region below sits in its own labeled
          HostBoundary, so one region throwing degrades that region instead of unmounting
          the root. app.boundaries.test.ts fails when a host is mounted outside one. */}
      {safe && (
        <HostBoundary label="safe-mode-strip">
          <SafeModeStrip />
        </HostBoundary>
      )}
      <HostBoundary label="header" fallback={<DegradedHeader />}>
        <Header
          onOpenCmdk={() => setCmdkOpen(true)}
          onToggleDrawer={() => setDrawerOpen((o) => !o)}
          menuOpen={drawerOpen && isMobile}
          warnings={warnings}
        />
      </HostBoundary>
      <HostBoundary label="daemon-banner">
        <DaemonDownBanner />
      </HostBoundary>
      {!safe && (
        <HostBoundary label="new-build-notice">
          <NewBuildNotice />
        </HostBoundary>
      )}
      {/* One Suspense at the Routes boundary: React Router renders exactly one
          matched lazy element, so a single fallback covers every route's chunk
          fetch (the Library has its own, inside its shell). The fallback reuses .body/.empty so layout doesn't jump. */}
      <ErrorBoundary resetKey={loc.pathname}>
      <Suspense fallback={<RouteFallback />}>
      <Routes>
        <Route
          path="/"
          element={
            <PageShell>
              {/* Its own boundary: the page keeps its shape while the code loads. */}
              <Suspense fallback={<LibraryPlaceholder />}>
                <Gallery />
              </Suspense>
            </PageShell>
          }
        />
        {/* Detail owns the full body (iframe + reader chrome) — no .view. */}
        <Route
          path="/a/:kb/*"
          element={
            <main id="main" className="body body--full">
              <Detail />
            </main>
          }
        />
        {/* All standalone routes are full-width (no filter rail). */}
        <Route
          path="/settings"
          element={
            <PageShell>
              <Settings />
            </PageShell>
          }
        />
        <Route
          path="/anchors"
          element={
            <PageShell>
              <AnchorsRoute />
            </PageShell>
          }
        />
        {/* v0.10 K3 — legacy redirect. The /anchors view's "Stale" tab
            replaces the dedicated dashboard; existing bookmarks land
            on the right tab. */}
        <Route
          path="/stale-anchors"
          element={<Navigate to="/anchors?filter=stale" replace />}
        />
        <Route
          path="/memory"
          element={
            <PageShell>
              <Memory />
            </PageShell>
          }
        />
        <Route
          path="/lists"
          element={
            <PageShell>
              <ListsRoute />
            </PageShell>
          }
        />
        <Route
          path="/lists/:kb/:id"
          element={
            <PageShell>
              <ListDetailRoute />
            </PageShell>
          }
        />
        {/* W2.4 — Boards v1: a reading list's entries on a JSON Canvas
            geometry sidecar. Full-width, like the list detail above. */}
        <Route
          path="/board/:kb/:listId"
          element={
            <PageShell>
              <BoardRoute />
            </PageShell>
          }
        />
        {/* What was done, project by project. `/day` was a page of its own: the Worklog sends it, and the addresses
            of the old session list, to where their content is now (`movedAddress`). */}
        {["/sessions", "/day"].map((path) => (
          <Route
            key={path}
            path={path}
            element={
              <PageShell>
                <WorklogRoute />
              </PageShell>
            }
          />
        ))}
        <Route
          path="/dispatch"
          element={
            <PageShell>
              <DispatchBoardRoute />
            </PageShell>
          }
        />
        <Route
          path="/guests"
          element={
            <PageShell>
              <GuestsRoute />
            </PageShell>
          }
        />
        {/* HUBDOOR — the Terminals hub (list) and one terminal's own page
            (TermShell wraps the lazy panel). /term/:id only redirects. */}
        <Route
          path="/terminals"
          element={
            <PageShell>
              <TerminalsPageRoute />
            </PageShell>
          }
        />
        {/* Not a terminal's address: no id has an underscore. */}
        <Route
          path="/terminals/_review"
          element={
            <PageShell>
              <TerminalsReviewRoute />
            </PageShell>
          }
        />
        <Route
          path="/terminals/_ideas"
          element={
            <PageShell>
              <TerminalsIdeasRoute />
            </PageShell>
          }
        />
        <Route
          path="/terminals/_before-off"
          element={
            <PageShell>
              <TerminalsBeforeOffRoute />
            </PageShell>
          }
        />
        <Route
          path="/terminals/_compare"
          element={
            <PageShell>
              <TerminalsCompareRoute />
            </PageShell>
          }
        />
        <Route
          path="/terminals/:id"
          element={
            <PageShell>
              <TermPageRoute />
            </PageShell>
          }
        />
        <Route path="/term/:id" element={<TermRedirect />} />
        {/* The way into a window of one project or group: it goes on at the Terminals page at once. */}
        <Route path="/w/p/:project" element={<WindowEntry />} />
        <Route path="/w/g/:group" element={<WindowEntry />} />
        <Route
          path="/send-file"
          element={
            <PageShell>
              <UploadFileRoute />
            </PageShell>
          }
        />
        {/* A4 — one session's page (`kb-session-card/1`). Full page, not a
            sheet; no hotkey — `g s` stays on /sessions. */}
        <Route
          path="/sessions/:sid"
          element={
            <PageShell>
              <SessionPageRoute />
            </PageShell>
          }
        />
        {/* kb Markdown note artifacts (`kb_core::notes`) — NOT the private
            comments in `.review/*.json`, which is /review-notes below. */}
        <Route
          path="/notes"
          element={
            <PageShell>
              <NotesRoute />
            </PageShell>
          }
        />
        {/* v0.40 TN — tag-filtered PRIVATE comments, one deep link per row.
            Not `/notes` above (kb note artifacts — a different entity with
            an unfortunately similar name); this is the review-comments
            namespace, and only the operator ever gets here. */}
        <Route
          path="/review-notes"
          element={
            <PageShell>
              <ReviewNotesRoute />
            </PageShell>
          }
        />
        {/* W3.R-c — one captured session, replayed beat by beat. Full
            width (no filter rail): the route owns two panes + a scrubber. */}
        <Route
          path="/replay/:kb/:sid"
          element={
            <PageShell>
              <ReplayRoute />
            </PageShell>
          }
        />
        {/* Unit 2 — the desk radiator: full-width, no filter rail, no
            interactivity beyond an artifact link. */}
        <Route
          path="/ambient"
          element={
            <PageShell>
              <AmbientRoute />
            </PageShell>
          }
        />
        {/* Z4 — fleet-wide open-comments inbox (full-width, no filter rail). */}
        <Route
          path="/inbox"
          element={
            <PageShell>
              <InboxRoute />
            </PageShell>
          }
        />
        {/* SL4 — the slate list + the board. The same shell /inbox uses; ?topic= filters and ?history=1 opens
            the drawer, both read off the URL by the route itself. */}
        <Route
          path="/slates"
          element={
            <PageShell>
              <SlatesRoute />
            </PageShell>
          }
        />
        <Route
          path="/slates/:slug"
          element={
            <PageShell>
              <SlateBoardRoute />
            </PageShell>
          }
        />
        {/* Track F — full search page. PageShell: the page owns
            its own search-specific filter rail internally (the Library's
            filters are not all honored by /api/search). */}
        <Route
          path="/search"
          element={
            <PageShell>
              <SearchRoute />
            </PageShell>
          }
        />
        <Route path="*" element={<NotFound />} />
      </Routes>
      </Suspense>
      </ErrorBoundary>
      {/* The Spine's DaemonStatus popover is the desktop status home; on a
          phone the NavSheet's status row opens the same DaemonDetail (no
          floating pill, PH2SHELLA). */}
      {isMobile && !isDetail && (
        <HostBoundary label="tab-bar" fallback={<DegradedTabBar />}>
          <BottomTabBar
            onToggleDrawer={() => {
              setNavPanel(null);
              setDrawerOpen((o) => !o);
            }}
            moreOpen={drawerOpen}
            warnings={warnings}
          />
        </HostBoundary>
      )}
      <HostBoundary label="hotkeys">
        <HotkeyRoot />
      </HostBoundary>
      {cmdkOpen && (
        <HostBoundary label="cmdk">
          <Cmdk kb={documentKb} onClose={() => setCmdkOpen(false)} />
        </HostBoundary>
      )}
      {captureOpen && (
        <HostBoundary label="capture">
          <CaptureSheet onClose={() => setCaptureOpen(false)} />
        </HostBoundary>
      )}
      <HostBoundary label="nav-sheet" fallback={<DegradedSheet open={drawerOpen && isMobile} onClose={() => setDrawerOpen(false)} />}>
        <NavSheet open={drawerOpen && isMobile} onClose={() => setDrawerOpen(false)}>
          <NavList
            onNavigate={() => setDrawerOpen(false)}
            onOpenPanel={(p) => {
              setDrawerOpen(false);
              setNavPanel(p);
            }}
            warnings={warnings}
          />
        </NavSheet>
      </HostBoundary>
      {isMobile && (
        <HostBoundary label="nav-panel">
          <NavPanelHost panel={navPanel} warnings={warnings} onClose={() => setNavPanel(null)} />
        </HostBoundary>
      )}
      <HostBoundary label="toasts">
        <Toasts />
      </HostBoundary>
      {/* An invisible host (renders null): the HostBoundary reports a throw on the
          status pill instead of unmounting the app. Skipped in safe mode. */}
      {!safe && (
        <HostBoundary label="notify">
          <NotifyHost />
        </HostBoundary>
      )}
      {/* Counts which pages are opened, on this daemon only (lib/pageCount.ts). */}
      {!safe && (
        <HostBoundary label="page-count">
          <PageCounter />
        </HostBoundary>
      )}
      {/* Which project the page is of, and its corpora, for the corpus menu and the "save in" lists. */}
      {!safe && (
        <HostBoundary label="project-here">
          <ProjectHereKeeper />
        </HostBoundary>
      )}
      {!safe && (
        <HostBoundary label="scope-title">
          <ScopeKeeper />
        </HostBoundary>
      )}
      {!safe && (
        <HostBoundary label="seen-marks">
          <SeenMarks />
        </HostBoundary>
      )}
      {!safe && (
        <HostBoundary label="looked-sync">
          <LookedSync />
        </HostBoundary>
      )}
      {!safe && (
        <HostBoundary label="push">
          <PushHost />
        </HostBoundary>
      )}
      {/* TERMUI: the in-memory live-status history behind the rail charts, and the one
          hover-preview card. App-wide hosts with no view of their own: the same guard and the
          same safe-mode skip as the notifier. */}
      {!safe && (
        <HostBoundary label="pulse">
          <PulseHost />
        </HostBoundary>
      )}
      {!safe && (
        <HostBoundary label="peek">
          <PeekHost />
        </HostBoundary>
      )}
    </div>
    </ConfirmProvider>
    </StatusBarProvider>
  );
}

// Suspense fallback while a lazy route chunk loads. Reuses the existing
// .body/.empty classes so the shell stays put and nothing reflows under it.
function RouteFallback() {
  return (
    <main id="main" className="body body--full">
      <div className="empty" aria-busy="true">
        Loading…
      </div>
    </main>
  );
}

// Body shell for the routed view: the scrolling `.view` (lib/pageScroller.ts).
// Detail + 404 keep their own bare body--full (no .view wrapper).
function PageShell({ children }: { children: ReactNode }) {
  return (
    <main id="main" className="body body--full">
      <section className="view">{children}</section>
    </main>
  );
}
