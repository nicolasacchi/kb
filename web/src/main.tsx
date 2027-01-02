import React, { useEffect } from "react";
import ReactDOM from "react-dom/client";
import { BrowserRouter } from "react-router-dom";
import { QueryClientProvider } from "@tanstack/react-query";
import App from "./app";
import { UI_PROBE } from "@kb/ui/probe";
import { applyPrefs, followOtherTabs, loadPrefs } from "./api/prefs";
import { queryClient, startSseInvalidationBridge } from "./api/queryClient";
import { sse } from "./api/sse";
import { startBackAgain } from "./terminal/backAgain";
import { appBase, routePath } from "./terminal/hub/scopeHere";
import { startWindowApp } from "./terminal/hub/windowApp";
import { startLinksOut } from "./terminal/linksOut";
import { startTerminalLink } from "./terminal/openLink";
import { seedPhoneDirectFromUrl } from "./terminal/phone/directSeed";
import ErrorBoundary from "./components/ErrorBoundary";
import { installClientErrorBeacon } from "./lib/clientErrorBeacon";
import ShellCrashCard from "./components/ShellCrashCard";
import { seedSafeModeFromUrl, recordRootCrash } from "./lib/safeMode";
import {
  installWindowErrorReporting,
  markBooted,
  onCaughtError,
  onRecoverableError,
  onUncaughtError,
} from "./lib/rootErrors";
import "./styles/tokens.css";
import "./styles/app.css";
import "./styles/chrome.css";
import "./styles/gallery.css";
import "./styles/frontpage.css";
import "./styles/search.css";
import "./styles/history.css";
import "./styles/sessions.css";
import "./styles/versions.css";
import "./styles/notes.css";
import "./styles/lists.css";
import "./styles/attachments.css";
import "./styles/score.css";
import "./styles/resurface.css";
// SL4 — the slate board. BEFORE mobile.css, like every other view sheet, so
// the ≤860px overrides there (and the .kb-pinsp sheet pattern this view
// reuses for its composer + history drawer) still win the cascade.
import "./styles/slates.css";
// Mobile shell overrides — imported LAST so its ≤860px / pointer:coarse
// rules win the cascade over the desktop-first chrome above.
import "./styles/mobile.css";
// BPH-A1 degraded-region fallbacks + the safe-mode strip.
import "./styles/degraded.css";
// PHUI2 phone stylesheets (unit 0b stubs, one per later unit): imported LAST so they follow
// mobile.css; every rule there is :root:root strength (see the header of each file).
import "./styles/phone/shell.css";
import "./styles/phone/shell-overlays.css";
import "./styles/phone/library.css";
import "./styles/phone/reader-bar.css";
import "./styles/phone/reader-tools.css";
import "./styles/phone/reader-comments.css";
import "./styles/phone/sessions.css";
import "./styles/phone/slates.css";
import "./styles/phone/triage.css";
import "./styles/phone/inbox-capture.css";
import "./styles/phone/long.css";
import "./styles/phone/choice.css";
import "./styles/phone/consent.css";
import "./styles/phone/snooze.css";
import "./styles/phone/pause.css";
import "./styles/phone/boardcols.css";
// DESKUI desktop stylesheets (unit DK-U0p stubs, one per later unit): imported LAST so they follow
// the phone sheets; every rule there is :root:root strength inside (min-width: 861px).
import "./styles/desk/shell.css";
import "./styles/desk/shell-overlays.css";
import "./styles/desk/library.css";
import "./styles/desk/reader.css";
import "./styles/desk/comments.css";
import "./styles/desk/sessions.css";
import "./styles/desk/slates.css";
import "./styles/desk/terminal.css";
import "./styles/desk/hub.css";
// editor.css (CodeMirror) moved into the lazy MarkdownEditor module (P2) so it
// loads on demand with the CM chunk instead of in the critical CSS.

// X1 — own scroll restoration ourselves (useScrollRestoration). Switch the
// browser's native restoration off so it doesn't race our rAF restore on
// back/forward + reload (both target the same offset, but the browser can fire
// before the virtualizer lays out, causing a one-frame jump).
if ("scrollRestoration" in history) history.scrollRestoration = "manual";

// BPH-A1: `?safe=1|0` (safe mode) is applied first, before anything can read the flag.
seedSafeModeFromUrl();
// BPH-A1: failures after boot are reported to the client error sink (the boot guard owns
// the ones before it).
installWindowErrorReporting();
// BPH-B2: the same sink also posts each failure to the daemon (memory-only ring there).
installClientErrorBeacon();

// PHIN3: `?direct=1|0` is applied before the router can rewrite the query.
seedPhoneDirectFromUrl();

// Witness: imports the shared ui/ source dir so it is compiled into this bundle (OL F1).
document.documentElement.dataset.kbUi = UI_PROBE;

// Apply saved prefs before first paint to avoid a theme flash on reload.
applyPrefs(loadPrefs());
followOtherTabs();

// One SSE → query-invalidation bridge for the app's lifetime (the
// subscriptions wire onto every daemon source, current and future).
startSseInvalidationBridge();

// A group or project as an app of its own: before anything reads the address.
startWindowApp();
startLinksOut();
// The address of a terminal: its code and its list are asked for now, side by side, not one after the other
// as the page draws.
const terminalReady = startTerminalLink({ pathname: routePath(), search: window.location.search }, queryClient);
// A terminal that waits for its next try hears from the page's own traffic that the daemon answers again.
startBackAgain(queryClient, sse);

const root = document.getElementById("root");
if (!root) throw new Error("#root missing");

// DEP-RR7 — react-router-dom 7 (a thin wrapper over react-router 7). The
// v6→v7 future flags this app opted into on 6.30.x (v7_startTransition,
// v7_relativeSplatPath — see the prior commit) are now the only behavior;
// `<BrowserRouter>` no longer takes a `future` prop.
// BPH-A1 — three layers end a root failure on a visible card instead of a blank page:
// the classic boot guard in index.html (before this module runs), the shell boundary below
// (everything, providers included), and these createRoot handlers. Setting them replaces
// React's default console logging, so the sink logs (errorSink.ts).
const reactRoot = ReactDOM.createRoot(root, { onUncaughtError, onCaughtError, onRecoverableError });
const render = (): void => reactRoot.render(
  <React.StrictMode>
    <ErrorBoundary
      label="shell"
      onCaught={() => {
        recordRootCrash();
      }}
      renderFallback={(error) => <ShellCrashCard error={error} />}
    >
      <BootMark />
      <BrowserRouter basename={appBase()}>
        <QueryClientProvider client={queryClient}>
          <App />
        </QueryClientProvider>
      </BrowserRouter>
    </ErrorBoundary>
  </React.StrictMode>,
);
// A terminal's own page waits a moment for its code (openLink.ts); every other page is drawn at once.
if (terminalReady === null) render();
else void terminalReady.then(render);

/// Renders nothing; its effect runs after the first commit and stands the boot guard down.
function BootMark(): null {
  useEffect(() => {
    markBooted();
  }, []);
  return null;
}
