// BSHELL — /terminals/:id (HUBDOOR; /term/:id redirects here), the terminal's own page, or two terminals
// side by side: /terminals/<left>?beside=<right> (`terminal/split/`). A thin route over `TermShell`: it reads
// the ids, the `["terms"]` rows (`useTerms`) and the admission bit, and says which pane is the active one:
// the shell, the terminals column and the tab's title follow that one.

import { Suspense, lazy, useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState, type ReactElement } from "react";
import { Link, useLocation, useNavigate, useParams } from "react-router-dom";
import { useQueryClient } from "@tanstack/react-query";
import { StateCard } from "@kb/ui/StateCard";
import { useIdentity } from "../hooks/useArtifactHost";
import { useDocumentTitle } from "../hooks/useDocumentTitle";
import { useIsMobile, usePhonePanel } from "../hooks/useIsMobile";
import { openTermParam } from "../lib/termId";
import { TerminalControls, cwdBase } from "../components/TermControls";
import { TermShell } from "../terminal/TermShell";
import { AgentLargeContext, useAgentLarge } from "../terminal/agents/agentLarge";
import { changesOf, closeChanges, copyOf, openChanges, showCopy } from "../terminal/changesview/changesUrl";
import { browserOf, closeBrowser } from "../terminal/browser/browserUrl";
import { useTerms } from "../terminal/useTerms";
import { resolveBinding } from "../terminal/binding";
import { buildHubUrl, fromHubState, hubDepth } from "../terminal/hub/termHub";
import { OPEN_LAST } from "../terminal/hub/openLast";
import { scopeRows } from "../terminal/hub/scope";
import { useScope } from "../terminal/hub/scopeHere";
import { useNoteLast } from "../terminal/hub/useOpenLast";
import { useScopeFacts } from "../terminal/hub/useScopeFacts";
import { useSwitchRows } from "../terminal/hub/useSwitchRows";
import { HubFrame } from "../terminal/hub/HubFrame";
import { useTermTitle } from "../terminal/useTermTitle";
import { clearDrafts, forgetDrafts } from "../terminal/drafts";
import { clearPool, forgetMissing } from "../terminal/enginePool";
import { askFocus, dropFocusIntent, focusPlace, moveKeyboard, muteKey, type FocusPlace } from "../terminal/focusIntent";
import { useFullscreenKey, usePageFullscreenOwner } from "../terminal/pageFullscreen";
import { minPanePx } from "../terminal/paneRoom";
import { useTermFont } from "../terminal/termFont";
import { roomLook, useHoldsTwo } from "../terminal/usePaneRoom";
import { SplitPanes } from "../terminal/split/SplitPanes";
import { TermPane } from "../terminal/split/TermPane";
import { activePane, otherPane, panesOf, splitUrl, swapPanes, type ActivePane, type PaneIds } from "../terminal/split/splitModel";
import { paneOfState, publishSplit } from "../terminal/split/splitPage";
import TermSwitcher from "../terminal/switcher/TermSwitcher";
import { useNoBrowserBack } from "../terminal/switcher/sideArrowsPage";
import { noteVisit } from "../terminal/switcher/visits";
import { useOtherPaneKey } from "../terminal/split/useOtherPaneKey";

const BrowserView = lazy(() => import("../terminal/browser/BrowserView").then((m) => ({ default: m.BrowserView })));
const ChangesView = lazy(() => import("../terminal/changesview/ChangesView").then((m) => ({ default: m.ChangesView })));

/** A just-launched term whose row may not be listed yet (navigation state). */
type LaunchHint = { id: string; harness: string };

function launchHint(state: unknown): LaunchHint | undefined {
  const l = (state as { launched?: { id?: unknown; harness?: unknown } } | null)?.launched;
  return l && typeof l.id === "string" && typeof l.harness === "string"
    ? { id: l.id, harness: l.harness }
    : undefined;
}

/** The router state of an entry that replaces this one: only the way back to the hub is kept. */
const keptState = (state: unknown): object | null => (hubDepth(state) > 0 ? fromHubState(hubDepth(state)) : null);

/** `typed`: the operator was typing in the terminal that went, and what comes next is no shortcut of the page. */
function NotFound({ title, typed, termId }: { title: string; typed: boolean; termId: string | null }): ReactElement {
  const box = useRef<HTMLDivElement>(null);
  const phone = useIsMobile();
  // In a window of one project or group the way on is that window, at its last terminal.
  const scope = useScope();
  const { name } = useScopeFacts(scope, scopeRows(useSwitchRows(), scope));
  const mine = scope !== null && termId !== null;
  useLayoutEffect(() => {
    if (typed) box.current?.focus();
    // eslint-disable-next-line react-hooks/exhaustive-deps -- once, when the terminal went
  }, []);
  return (
    <div data-testid="term-not-found" ref={box} tabIndex={typed ? -1 : undefined} onKeyDown={(e) => (e.target === e.currentTarget ? muteKey(e) : undefined)}>
      <StateCard kind="empty" title={mine ? "This terminal has ended." : title} reason={mine ? undefined : "It may have ended."} />
      <p>
        {mine ? (
          <Link to={buildHubUrl()} state={OPEN_LAST} data-testid="term-back-to-scope">
            Back to {name === null ? "this window" : <bdi>{name}</bdi>}
          </Link>
        ) : (
          <Link to="/sessions">Back to sessions</Link>
        )}
      </p>
      {/* The way on by the keyboard: the list of terminals opens by its key. */}
      {termId === null ? null : <TermSwitcher currentId={termId} keyOnly sheet={phone} />}
    </div>
  );
}

export default function TermPageRoute(): ReactElement {
  const { id } = useParams();
  const termId = openTermParam(id ?? null);
  const identity = useIdentity();
  const { terms, isLoading, isError } = useTerms();
  const qc = useQueryClient();
  const navigate = useNavigate();
  const location = useLocation();
  // The panel owns the phone/desktop choice; the End/switcher placement keeps the
  // width predicate the hosts always used (a landscape phone keeps the dock tall).
  const narrow = useIsMobile();
  const phonePanel = usePhonePanel();
  const refused = identity !== null && identity.terminal_admitted !== true;
  useEffect(() => {
    if (!refused) return;
    clearPool();
    clearDrafts();
  }, [refused]);

  // The launch hint is consumed once: remembered here, then cleared from
  // history.state so a reload cannot resurrect a panel for a dead id. It stands in for a row that is not
  // listed yet, never for one that was (a Restart lands on a NEW id, whose hint is its own).
  const hints = useRef(new Map<string, LaunchHint>());
  const listedOnce = useRef(new Set<string>());
  // The same launch tells the panel to fit its grid to this window once (the panel checks that the
  // terminal really is new). It holds for the launched terminal only until the reader leaves it.
  const launched = useRef(new Set<string>());
  const stateHint = launchHint(location.state);
  if (stateHint) {
    hints.current.set(stateHint.id, stateHint);
    launched.current.add(stateHint.id);
  }
  const rowOf = (id: string) => terms.find((t) => t.id === id);
  const hintOf = (id: string): LaunchHint | undefined => (listedOnce.current.has(id) ? undefined : hints.current.get(id));
  const panes = panesOf(termId, location.search, (id) => rowOf(id) !== undefined || hintOf(id) !== undefined);
  // The phone layout holds one terminal, the first of the two: the other is a tap away in its switcher.
  const ids: PaneIds | null = panes === null ? null : phonePanel ? [panes.ids[0]] : panes.ids;
  for (const id of ids ?? []) if (rowOf(id)) listedOnce.current.add(id);
  if (ids !== null) for (const id of launched.current) if (!(ids as readonly string[]).includes(id)) launched.current.delete(id);

  // The active pane. It belongs to the page, not to the address: an entry may name the pane it opened, and
  // that is read once, when the entry is entered, and cleared from it (below), so neither Back nor a reload
  // says it again. From then on it is where the focus was last.
  const [held, setHeld] = useState<{ entry: string; pane: ActivePane | null }>({ entry: "", pane: null });
  let active: string | null = null;
  if (ids !== null) {
    const entered = held.entry !== location.key;
    const named = entered ? paneOfState(location.state) : null;
    const pane = activePane(named !== null ? { id: named, side: held.pane?.side ?? 0 } : held.pane, ids);
    active = pane.id;
    if (entered || pane.id !== held.pane?.id || pane.side !== held.pane.side) setHeld({ entry: location.key, pane });
  }
  // Also for a pane under the other one's full screen: the active pane covers the page, so this one does then.
  const activate = useCallback((id: string): void => {
    setHeld((h) => (h.pane?.id === id ? h : { ...h, pane: { id, side: h.pane?.side ?? 0 } }));
  }, []);
  // What an entry's state says is used once: the launch at once, the pane when there is one to make active.
  const spent = stateHint !== undefined || (active !== null && paneOfState(location.state) !== null);
  useEffect(() => {
    if (spent) void navigate({ pathname: location.pathname, search: location.search, hash: location.hash }, { replace: true, state: keptState(location.state) });
  }, [spent, navigate, location.pathname, location.search, location.hash, location.state]);
  // The keyboard is in the active pane: whatever made another one that (a key, a press, a notification, Back,
  // a terminal that went), it comes along. Read while the old panes still stand: one that goes takes it away.
  const wasActive = useRef<string | null>(null);
  const place = useRef<FocusPlace | null>(null);
  const shownAt = location.pathname + location.search;
  const wasAt = useRef(shownAt);
  if (wasActive.current !== active) place.current = focusPlace();
  useLayoutEffect(() => {
    const was = wasActive.current;
    // Another address is the operator's own; at the same one a terminal that went has ended somewhere else.
    const byItself = was !== null && wasAt.current === shownAt && ids?.includes(was) === false;
    if (was !== null && active !== null && place.current !== null && !phonePanel) moveKeyboard(active, place.current, byItself);
    wasActive.current = active;
    // eslint-disable-next-line react-hooks/exhaustive-deps -- another layout of the page moves no focus
  }, [active]);
  useLayoutEffect(() => void (wasAt.current = shownAt), [shownAt]);
  // The list of terminals offers the one that was open before this one.
  useEffect(() => {
    if (active !== null && !refused) noteVisit(active);
  }, [active, refused]);
  // And its window opens at it again, from an address that names no terminal.
  useNoteLast(refused ? null : active);

  const pair = ids?.length === 2;
  const both = useHoldsTwo() && pair;
  const idKey = ids?.join(" ") ?? "";
  useLayoutEffect(() => {
    const now = idKey.split(" ");
    // A terminal alone on its own address is what everybody takes the address for anyway.
    if (active === null || phonePanel || refused || (now.length === 1 && now[0] === termId)) return publishSplit(null);
    publishSplit({ pageId: termId, ids: now as unknown as PaneIds, active, shown: both ? now : [active], activate });
  }, [idKey, active, both, phonePanel, refused, termId, activate]);
  useLayoutEffect(() => () => publishSplit(null), []);
  useOtherPaneKey(pair, activate);
  useNoBrowserBack(!refused);
  // Full screen is this page's: a change of what it shows keeps it, and it ends when nothing can be shown.
  const lost = refused || (identity !== null && active === null && !isLoading);
  usePageFullscreenOwner(!lost, phonePanel);
  useFullscreenKey(!lost && active !== null && !phonePanel);

  // The terminals this tab keeps open go when their rows leave the list (ended and removed, or restarted
  // under a new id), and all of them when access is lost. The ones on screen are kept until the reader leaves
  // them: hence again on a switch, and on the way out.
  const listed = !isLoading && !isError;
  useEffect(() => {
    if (!listed) return;
    const forget = (): void => {
      const present = new Set(terms.map((t) => t.id));
      forgetMissing(present);
      forgetDrafts(present);
    };
    forget();
    return forget;
  }, [listed, terms, idKey]);

  const row = active === null ? undefined : rowOf(active);
  const harnessOf = (id: string): string => rowOf(id)?.harness ?? hintOf(id)?.harness ?? "terminal";
  const harness = active === null ? "terminal" : harnessOf(active);
  const base = row ? cwdBase(row.cwd) : "";
  // TERMUI: the terminal's automatic name (the one the hub, the switcher and the title bar show),
  // read off the shared caches.
  const named = useTermTitle(active ?? "");
  const autoName = named !== null && named.source !== "fallback" ? named.title : null;

  // The tab title names the active terminal while it is open, through the shared
  // title module (so the attention prefix composes): its automatic name when it
  // has one, else harness and directory. Null until the row or the launch hint
  // exists, which falls back to "kb".
  let tabTitle: string | null = null;
  if (autoName !== null) tabTitle = `${autoName} · ${harness} — terminal`;
  else if (active !== null) tabTitle = base ? `${harness} · ${base} — terminal` : `${harness} — terminal`;
  useDocumentTitle(tabTitle, { bare: true });

  // The narrowest pane is counted in columns at the terminal's text size.
  const font = useTermFont();
  const minPane = useMemo(() => minPanePx({ ...roomLook(), font }), [font]);

  const agentLarge = useAgentLarge((ids ?? []).filter((id) => rowOf(id)?.ended === undefined));

  const retry = useCallback((): void => void qc.invalidateQueries({ queryKey: ["terms"] }), [qc]);
  // One function for the life of the page: what it is handed to is not drawn again for every change of address.
  const here = useRef(location);
  here.current = location;
  const review = useCallback((id: string, copy?: string): void => openChanges(navigate, here.current, id, copy ?? null), [navigate]);

  if (identity === null) {
    return <StateCard kind="loading" title="Loading terminal" />;
  }
  if (refused) {
    return (
      <StateCard
        kind="refused"
        title="Terminals are not enabled"
        reason="This daemon does not admit terminal access for this caller."
      />
    );
  }
  const notFound = (title: string): ReactElement => <NotFound title={title} termId={termId} typed={place.current?.inTerminal === true && !phonePanel} />;
  if (panes === null || ids === null || active === null) {
    if (termId === null) return notFound("Not a terminal id");
    if (isLoading) return <StateCard kind="loading" title="Loading terminal" reason={termId} />;
    if (isError) {
      return (
        <div data-testid="term-list-error">
          <StateCard
            kind="degraded"
            title="Cannot read the terminal list"
            reason={`Terminal ${termId} cannot be opened yet.`}
            actions={[{ label: "Retry", onClick: retry, key: "retry" }]}
          />
        </div>
      );
    }
    return notFound("Terminal not found");
  }

  // BINDFIX: `b.sid` may be the server's cwd guess (`b.presumed`): it feeds READS only. Navigation
  // keeps the verified id.
  const b = resolveBinding(row);
  // A landscape phone (wide, but the panel is the phone one) keeps the shell bar's End exactly as before: its
  // DOM is not part of this unit. A desktop panel has no shell bar and no TerminalControls at all.
  const landscapePhoneControls =
    phonePanel && !narrow ? (
      <TerminalControls
        target={{ termId: active, harness, cwd: row?.cwd, stale: row?.stale === true, ended: row?.pane_dead === true }}
        onEnded={retry}
      />
    ) : undefined;
  /** No terminal stays: another page takes the place of this one. */
  const leave = (url: string): void => agentLarge.move({ url, ids: [], state: () => null });
  /** The panel's Close, and the phone's Back over it (`back`). */
  const close = (id: string, byFinger = false, back = false): void => {
    // One of two: the other one stays, alone, with the keyboard. Back does not open again what was closed.
    const rest = otherPane(ids, id);
    if (rest !== null) {
      const start = (): void => (byFinger ? dropFocusIntent() : askFocus(rest));
      return agentLarge.move({ url: buildHubUrl({ id: rest }), ids: [rest], state: keptState, start });
    }
    // An entry reached from the Terminals page pops straight back to it, with its filters and its scroll (depth
    // counts the switches too). Any other one: Close opens the Terminals page in its place, on every screen.
    const depth = hubDepth(location.state);
    if (depth > 0) return void navigate(-depth);
    // A Back is no Close: it goes on to the terminal's session page, where such a terminal is opened from.
    const its = resolveBinding(rowOf(id));
    const sessionId = back && !its.presumed ? its.sid : undefined;
    leave(sessionId ? `/sessions/${encodeURIComponent(sessionId)}` : buildHubUrl({}));
  };
  const rewrite = (to: PaneIds): void => agentLarge.move({ url: splitUrl(to), ids: to, state: keptState });
  const reviewed = changesOf(location.search);
  const browsed = browserOf(location.search, ids[0]);

  const page = (
    <HubFrame termId={active} panes={both ? 2 : 1}>
      <TermShell
        termId={active}
        harness={harness}
        sid={b.sid}
        presumed={b.presumed}
        cwd={b.cwd}
        project={b.project}
        toolbarInHeader={!narrow}
        header={landscapePhoneControls}
        panelsOf={both ? (named?.title ?? harness) : undefined}
        openReview={review}
      >
        <SplitPanes
          ids={ids}
          two={both}
          active={active}
          address={location.pathname + location.search}
          problem={listed ? panes.problem : null}
          minPane={minPane}
          phone={phonePanel}
          onActivate={activate}
          onDismissProblem={() => rewrite(ids)}
          factsOf={(id) => {
            const its = resolveBinding(rowOf(id));
            return { harness: harnessOf(id), sid: its.sid, presumed: its.presumed, cwd: its.cwd, project: its.project };
          }}
          renderPane={(id) => (
            <TermPane
              termId={id}
              harness={harnessOf(id)}
              row={rowOf(id)}
              binding={resolveBinding(rowOf(id))}
              fitOnOpen={launched.current.has(id)}
              onClose={(byFinger, back) => close(id, byFinger, back)}
              onEnded={retry}
              onSwapSides={pair ? () => rewrite(swapPanes(ids)) : undefined}
              onRemoved={() => {
                // BPH-S3: the ended card's Remove. The other pane stays, alone; with none, the hub.
                const rest = otherPane(ids, id);
                if (rest !== null) return agentLarge.move({ url: buildHubUrl({ id: rest }), ids: [rest], state: keptState });
                leave(buildHubUrl({}));
              }}
            />
          )}
        />
      </TermShell>
    </HubFrame>
  );
  // Over the page, not in it: the terminals stay as they are under it, whatever stands in their place.
  return (
    <>
      <AgentLargeContext.Provider value={agentLarge}>{page}</AgentLargeContext.Provider>
      {reviewed !== null && (ids as readonly string[]).includes(reviewed) ? (
        <Suspense fallback={null}>
          <ChangesView
            key={reviewed}
            termId={reviewed}
            copy={copyOf(location.search)}
            onCopy={(copy) => showCopy(navigate, here.current, copy)}
            onClose={() => closeChanges(navigate, here.current)}
          />
        </Suspense>
      ) : browsed !== null && (ids as readonly string[]).includes(browsed) ? (
        <Suspense fallback={null}>
          <BrowserView key={browsed} termId={browsed} onClose={() => closeBrowser(navigate, here.current)} />
        </Suspense>
      ) : null}
    </>
  );
}
