import { lazy, Suspense, useEffect, useMemo, useRef, useState, type ReactNode } from "react";
import {
  Navigate,
  Route,
  Routes,
  useLocation,
  useNavigate,
  useSearchParams,
} from "react-router-dom";
import Header from "./components/chrome/Header";
import { QueryStatsProvider } from "./components/chrome/queryStats";
import { StatusBarProvider } from "./components/chrome/DaemonStatus";
import Sidebar from "./components/chrome/Sidebar";
import NavSheet from "./components/chrome/NavSheet";
import NavList from "./components/chrome/NavList";
import { NavPanelHost, type NavPanel } from "./components/chrome/NavPanels";
import { Disclosure } from "@kb/ui/Disclosure";
import BottomTabBar from "./components/chrome/BottomTabBar";
import DaemonDownBanner from "./components/chrome/DaemonDownBanner";
import NewBuildNotice from "./components/chrome/NewBuildNotice";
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
import { useActiveKb, useExplicitKb } from "./hooks/useActiveKb";
import { useDocumentKb } from "./hooks/useDocumentKb";
import { useKbs } from "./hooks/useKbs";
import {
  loadLastKb,
  saveLastKb,
  coldSeedKb,
  coldSeedShell,
  loadHome,
} from "./api/prefs";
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
const SessionsRoute = lazy(() => import("./routes/sessions"));
const SessionPageRoute = lazy(() => import("./routes/sessionPage"));
// One day, project by project.
const DayRoute = lazy(() => import("./routes/day"));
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

// SPA shell. Persistent two-row chrome (topbar + main body with left
// rail) wraps the routed view. The left rail mirrors HOME-tab sidebar
// in the TUI; the topbar holds branding + Cmd+K affordance.
//
// Detail view bypasses the left rail because the iframed artifact
// needs the full body width — it's its own visual context.
export default function App() {
  const [cmdkOpen, setCmdkOpen] = useState(false);
  const [drawerOpen, setDrawerOpen] = useState(false);
  // PH2SHELLA - the panel (saved queries, icon guide, daemon status) that has
  // REPLACED the NavSheet; null when none. Modal sheets are mutually exclusive.
  const [navPanel, setNavPanel] = useState<NavPanel | null>(null);
  const [captureOpen, setCaptureOpen] = useState(false);
  const [params] = useSearchParams();
  // Resolved active kb (path kb on a reader, else ?kb=, else the first document
  // corpus).
  const activeKb = useActiveKb() ?? undefined;
  // The command palette searches the documents: the corpus the user is in, or,
  // with a memory or a session open, the document corpus used last. Memories
  // and sessions have their own groups there.
  const documentKb = useDocumentKb() ?? undefined;
  const loc = useLocation();
  const navigate = useNavigate();
  const isMobile = useIsMobile();

  // K1 — remember the active corpus across sessions. Write on every change…
  const explicitKb = useExplicitKb();
  const { data: kbs } = useKbs();
  useEffect(() => {
    if (activeKb) saveLastKb(activeKb);
  }, [activeKb]);
  // …and read ONCE, on a truly cold entry (bare "/", no explicit kb), to land
  // the user back in their last space instead of always the first corpus.
  // Per-tab live selection stays the URL (so two tabs on different kbs never
  // fight); lastKb only seeds the very first view. Validated against the live
  // kb list so a reconfigured daemon never resurrects a dead corpus (#13), and
  // skipped when it already equals the kbs[0] default (no spurious ?kb=).
  //
  // W3.M-d rides the SAME one-shot: `Prefs.home` decides only where a truly
  // bare "/" lands (`coldSeedShell`, which refuses anything carrying a query
  // string). It defaults to "grid" and the operator must flip it in Settings
  // — the evidence gate for map-home (criterion recorded in api/prefs.ts).
  // Both seeds fold into ONE `navigate`, so a map-home operator who also has
  // a remembered corpus gets `/?kb=…&shell=map` in a single replace.
  const coldSeeded = useRef(false);
  useEffect(() => {
    if (coldSeeded.current) return;
    if (!kbs || kbs.length === 0) return; // wait for the kb list to load
    coldSeeded.current = true; // one-shot for the app's lifetime
    const target = coldSeedKb({
      kbs: kbs.map((k) => k.name),
      explicitKb,
      pathname: loc.pathname,
      lastKb: loadLastKb(),
    });
    const shell = coldSeedShell({
      home: loadHome(),
      pathname: loc.pathname,
      search: loc.search,
    });
    if (!target && !shell) return;
    const p = new URLSearchParams();
    if (target) p.set("kb", target);
    if (shell) p.set("shell", shell);
    navigate(`/?${p.toString()}`, { replace: true });
  }, [kbs, explicitKb, loc.pathname, loc.search, navigate]);
  // Detail (/a/:kb/*) has no filter rail, so the drawer shows nav only there.
  const isDetail = loc.pathname.startsWith("/a/");

  // kb2 C2 — the left filter rail shows ONLY on the filterable corpus views:
  // `/` with view grid/list/atlas. Everywhere else (history, memory, lists,
  // notes, sessions, anchors, settings, detail, 404) renders full-width. The
  // old per-route `body--with-rail` literals over-showed the rail on views
  // where tag/folder/cap filtering is meaningless.
  // W3.M-d — the map-home shell owns the full body width (a full-bleed map
  // plus its own projection panel), so the filter rail steps aside exactly
  // like it does on history/canvas.
  const galleryView = params.get("view");
  const shellMap = params.get("shell") === "map";
  const showRail =
    loc.pathname === "/" &&
    !shellMap &&
    (galleryView === null ||
      galleryView === "grid" ||
      galleryView === "list" ||
      galleryView === "atlas");

  // Close the mobile drawer when the route changes. Keyed on pathname ONLY —
  // a nav row also closes it via onNavigate, while filter taps in the drawer
  // change `?…` search params and must NOT slam it shut, so several
  // tags/folders can be toggled in one pass.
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
    <QueryStatsProvider>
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
        {/* Gallery is the only route that can show the filter rail. */}
        <Route
          path="/"
          element={
            <RailShell rail={showRail}>
              {/* Its own boundary: the rail is there at once, and the page keeps its shape while the code loads. */}
              <Suspense fallback={<LibraryPlaceholder />}>
                <Gallery />
              </Suspense>
            </RailShell>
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
            <RailShell rail={false}>
              <Settings />
            </RailShell>
          }
        />
        <Route
          path="/anchors"
          element={
            <RailShell rail={false}>
              <AnchorsRoute />
            </RailShell>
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
            <RailShell rail={false}>
              <Memory />
            </RailShell>
          }
        />
        <Route
          path="/lists"
          element={
            <RailShell rail={false}>
              <ListsRoute />
            </RailShell>
          }
        />
        <Route
          path="/lists/:kb/:id"
          element={
            <RailShell rail={false}>
              <ListDetailRoute />
            </RailShell>
          }
        />
        {/* W2.4 — Boards v1: a reading list's entries on a JSON Canvas
            geometry sidecar. Full-width, like the list detail above. */}
        <Route
          path="/board/:kb/:listId"
          element={
            <RailShell rail={false}>
              <BoardRoute />
            </RailShell>
          }
        />
        <Route
          path="/sessions"
          element={
            <RailShell rail={false}>
              <SessionsRoute />
            </RailShell>
          }
        />
        {/* What happened on one day; `?d=YYYY-MM-DD` in the browser's own time zone, today without it. */}
        <Route
          path="/day"
          element={
            <RailShell rail={false}>
              <DayRoute />
            </RailShell>
          }
        />
        <Route
          path="/dispatch"
          element={
            <RailShell rail={false}>
              <DispatchBoardRoute />
            </RailShell>
          }
        />
        <Route
          path="/guests"
          element={
            <RailShell rail={false}>
              <GuestsRoute />
            </RailShell>
          }
        />
        {/* HUBDOOR — the Terminals hub (list) and one terminal's own page
            (TermShell wraps the lazy panel). /term/:id only redirects. */}
        <Route
          path="/terminals"
          element={
            <RailShell rail={false}>
              <TerminalsPageRoute />
            </RailShell>
          }
        />
        {/* Not a terminal's address: no id has an underscore. */}
        <Route
          path="/terminals/_review"
          element={
            <RailShell rail={false}>
              <TerminalsReviewRoute />
            </RailShell>
          }
        />
        <Route
          path="/terminals/_ideas"
          element={
            <RailShell rail={false}>
              <TerminalsIdeasRoute />
            </RailShell>
          }
        />
        <Route
          path="/terminals/_compare"
          element={
            <RailShell rail={false}>
              <TerminalsCompareRoute />
            </RailShell>
          }
        />
        <Route
          path="/terminals/:id"
          element={
            <RailShell rail={false}>
              <TermPageRoute />
            </RailShell>
          }
        />
        <Route path="/term/:id" element={<TermRedirect />} />
        <Route
          path="/send-file"
          element={
            <RailShell rail={false}>
              <UploadFileRoute />
            </RailShell>
          }
        />
        {/* A4 — one session's page (`kb-session-card/1`). Full page, not a
            sheet; no hotkey — `g s` stays on /sessions. */}
        <Route
          path="/sessions/:sid"
          element={
            <RailShell rail={false}>
              <SessionPageRoute />
            </RailShell>
          }
        />
        {/* kb Markdown note artifacts (`kb_core::notes`) — NOT the private
            comments in `.review/*.json`, which is /review-notes below. */}
        <Route
          path="/notes"
          element={
            <RailShell rail={false}>
              <NotesRoute />
            </RailShell>
          }
        />
        {/* v0.40 TN — tag-filtered PRIVATE comments, one deep link per row.
            Not `/notes` above (kb note artifacts — a different entity with
            an unfortunately similar name); this is the review-comments
            namespace, and only the operator ever gets here. */}
        <Route
          path="/review-notes"
          element={
            <RailShell rail={false}>
              <ReviewNotesRoute />
            </RailShell>
          }
        />
        {/* W3.R-c — one captured session, replayed beat by beat. Full
            width (no filter rail): the route owns two panes + a scrubber. */}
        <Route
          path="/replay/:kb/:sid"
          element={
            <RailShell rail={false}>
              <ReplayRoute />
            </RailShell>
          }
        />
        {/* Unit 2 — the desk radiator: full-width, no filter rail, no
            interactivity beyond an artifact link. */}
        <Route
          path="/ambient"
          element={
            <RailShell rail={false}>
              <AmbientRoute />
            </RailShell>
          }
        />
        {/* Z4 — fleet-wide open-comments inbox (full-width, no filter rail). */}
        <Route
          path="/inbox"
          element={
            <RailShell rail={false}>
              <InboxRoute />
            </RailShell>
          }
        />
        {/* SL4 — the slate list + the board. Full-width (rail={false}),
            the same shell /inbox uses; ?topic= filters and ?history=1 opens
            the drawer, both read off the URL by the route itself. */}
        <Route
          path="/slates"
          element={
            <RailShell rail={false}>
              <SlatesRoute />
            </RailShell>
          }
        />
        <Route
          path="/slates/:slug"
          element={
            <RailShell rail={false}>
              <SlateBoardRoute />
            </RailShell>
          }
        />
        {/* Track F — full search page. RailShell rail=false: the page owns
            its own search-specific filter rail internally (the gallery
            Sidebar's tag/cap/since filters aren't honored by /api/search). */}
        <Route
          path="/search"
          element={
            <RailShell rail={false}>
              <SearchRoute />
            </RailShell>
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
          {!isDetail && (
            <Disclosure title="Filters" defaultOpen={loc.pathname === "/"} className="kb-navsheet__filters">
              <Sidebar />
            </Disclosure>
          )}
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
    </QueryStatsProvider>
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

// Body shell for the routed view. `rail` toggles the left filter rail
// (gallery grid/list/atlas only); every other route renders full-width.
// Detail + 404 keep their own bare body--full (no .view wrapper).
function RailShell({
  rail,
  children,
}: {
  rail: boolean;
  children: ReactNode;
}) {
  return (
    <main id="main" className={`body ${rail ? "body--with-rail" : "body--full"}`}>
      {rail && <Sidebar />}
      <section className="view">{children}</section>
    </main>
  );
}
