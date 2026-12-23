// BSHELL — /terminals/:id (HUBDOOR; /term/:id redirects here), the terminal's own page, or two terminals
// side by side: /terminals/<left>?beside=<right> (`terminal/split/`). A thin route over `TermShell`: it reads
// the ids, the `["terms"]` rows (`useTerms`) and the admission bit, and says which pane is the active one:
// the shell, the terminals column and the tab's title follow that one.

import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState, type ReactElement } from "react";
import { Link, useLocation, useNavigate, useParams } from "react-router-dom";
import { useQueryClient } from "@tanstack/react-query";
import { StateCard } from "@kb/ui/StateCard";
import { useIdentity } from "../hooks/useArtifactHost";
import { useDocumentTitle } from "../hooks/useDocumentTitle";
import { useIsMobile, usePhonePanel } from "../hooks/useIsMobile";
import { openTermParam } from "../lib/termId";
import { TerminalControls, cwdBase } from "../components/TermControls";
import { TermShell } from "../terminal/TermShell";
import { useTerms } from "../terminal/useTerms";
import { resolveBinding } from "../terminal/binding";
import { buildHubUrl, fromHubState, hubDepth } from "../terminal/hub/termHub";
import { HubFrame } from "../terminal/hub/HubFrame";
import { useTermTitle } from "../terminal/useTermTitle";
import { clearPool, forgetMissing } from "../terminal/enginePool";
import { askFocus } from "../terminal/focusIntent";
import { minPanePx } from "../terminal/paneRoom";
import { useTermFont } from "../terminal/termFont";
import { roomLook, useHoldsTwo } from "../terminal/usePaneRoom";
import { SplitPanes } from "../terminal/split/SplitPanes";
import { TermPane } from "../terminal/split/TermPane";
import { activePane, otherPane, panesOf, splitUrl, swapPanes, type ActivePane, type PaneIds } from "../terminal/split/splitModel";
import { paneCovered, paneOfState, publishSplit } from "../terminal/split/splitPage";
import { useOtherPaneKey } from "../terminal/split/useOtherPaneKey";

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
    if (refused) clearPool();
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
  const hasStateHint = stateHint !== undefined;
  useEffect(() => {
    if (hasStateHint) void navigate({ pathname: location.pathname, search: location.search, hash: location.hash }, { replace: true, state: keptState(location.state) });
  }, [hasStateHint, navigate, location.pathname, location.search, location.hash, location.state]);

  const rowOf = (id: string) => terms.find((t) => t.id === id);
  const hintOf = (id: string): LaunchHint | undefined => (listedOnce.current.has(id) ? undefined : hints.current.get(id));
  const panes = panesOf(termId, location.search, (id) => rowOf(id) !== undefined || hintOf(id) !== undefined);
  // The phone layout holds one terminal, the first of the two: the other is a tap away in its switcher.
  const ids: PaneIds | null = panes === null ? null : phonePanel ? [panes.ids[0]] : panes.ids;
  for (const id of ids ?? []) if (rowOf(id)) listedOnce.current.add(id);
  if (ids !== null) for (const id of launched.current) if (!(ids as readonly string[]).includes(id)) launched.current.delete(id);

  // The active pane. It belongs to the page, not to the address: an entry may name the pane it opened, and
  // that is read once, when the entry is entered; from then on it is where the focus was last.
  const [held, setHeld] = useState<{ entry: string; pane: ActivePane | null }>({ entry: "", pane: null });
  let active: string | null = null;
  if (ids !== null) {
    const entered = held.entry !== location.key;
    const named = entered ? paneOfState(location.state) : null;
    const pane = activePane(named !== null ? { id: named, side: held.pane?.side ?? 0 } : held.pane, ids);
    active = pane.id;
    if (entered || pane.id !== held.pane?.id || pane.side !== held.pane.side) setHeld({ entry: location.key, pane });
  }
  const activate = useCallback((id: string): void => {
    // A pane under another one's full screen cannot be seen, so nothing goes to it.
    if (paneCovered(id)) return;
    setHeld((h) => (h.pane?.id === id ? h : { ...h, pane: { id, side: h.pane?.side ?? 0 } }));
  }, []);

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

  // The terminals this tab keeps open go when their rows leave the list (ended and removed, or restarted
  // under a new id), and all of them when access is lost. The ones on screen are kept until the reader leaves
  // them: hence again on a switch, and on the way out.
  const listed = !isLoading && !isError;
  useEffect(() => {
    if (!listed) return;
    const forget = (): void => forgetMissing(new Set(terms.map((t) => t.id)));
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

  const retry = useCallback((): void => void qc.invalidateQueries({ queryKey: ["terms"] }), [qc]);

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
  const notFound = (title: string): ReactElement => (
    <div data-testid="term-not-found">
      <StateCard kind="empty" title={title} reason="It may have ended." />
      <p>
        <Link to="/sessions">Back to sessions</Link>
      </p>
    </div>
  );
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
  const close = (id: string): void => {
    // One of two: the other one stays, alone, with the keyboard. Back does not open again what was closed.
    const rest = otherPane(ids, id);
    if (rest !== null) {
      askFocus(rest);
      return void navigate(buildHubUrl({ id: rest }), { replace: true, state: keptState(location.state) });
    }
    const its = resolveBinding(rowOf(id));
    const sessionId = its.presumed ? undefined : its.sid;
    // HUBPHONE: on a phone, an entry reached from the hub pops straight back to it (depth counts the
    // switches too); anything else leaves as before: its session page, else the hub (replace).
    if (narrow) {
      const depth = hubDepth(location.state);
      if (depth > 0) return void navigate(-depth);
      return void navigate(sessionId ? `/sessions/${encodeURIComponent(sessionId)}` : buildHubUrl({}), { replace: true });
    }
    void navigate(sessionId ? `/sessions/${encodeURIComponent(sessionId)}` : "/sessions", { replace: true });
  };
  const rewrite = (to: PaneIds): void => void navigate(splitUrl(to), { replace: true, state: keptState(location.state) });

  return (
    <HubFrame termId={active} panes={both ? 2 : 1}>
      <TermShell
        termId={active}
        harness={harness}
        sid={b.sid}
        presumed={b.presumed}
        cwd={b.cwd}
        toolbarInHeader={!narrow}
        header={landscapePhoneControls}
        panelsOf={both ? (named?.title ?? harness) : undefined}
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
            return { harness: harnessOf(id), sid: its.sid, presumed: its.presumed, cwd: its.cwd };
          }}
          renderPane={(id) => (
            <TermPane
              termId={id}
              harness={harnessOf(id)}
              row={rowOf(id)}
              binding={resolveBinding(rowOf(id))}
              fitOnOpen={launched.current.has(id)}
              onClose={() => close(id)}
              onEnded={retry}
              onSwapSides={pair ? () => rewrite(swapPanes(ids)) : undefined}
            />
          )}
        />
      </TermShell>
    </HubFrame>
  );
}
