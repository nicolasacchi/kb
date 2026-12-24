// BSHELL — /terminals/:id (HUBDOOR; /term/:id redirects here), the terminal's own page. A thin route over `TermShell`:
// it reads the id (`openTermParam`), the `["terms"]` row (`useTerms`) and the
// admission bit, then wraps the lazy `TerminalPanel` (the same seam the slot
// and the launched-terminal host use, so xterm stays out of the main chunk).

import { Suspense, lazy, useEffect, useMemo, useRef, useState, type ReactElement } from "react";
import { Link, useLocation, useNavigate, useParams } from "react-router-dom";
import { useQueryClient } from "@tanstack/react-query";
import { StateCard } from "@kb/ui/StateCard";
import { useIdentity } from "../hooks/useArtifactHost";
import { useDocumentTitle } from "../hooks/useDocumentTitle";
import { useIsMobile, usePhonePanel } from "../hooks/useIsMobile";
import { openTermParam } from "../lib/termId";
import { TerminalControls, cwdBase, useEndTerm } from "../components/TermControls";
import { TermShell } from "../terminal/TermShell";
import { useTerms } from "../terminal/useTerms";
import { resolveBinding } from "../terminal/binding";
import { BindingChip } from "../terminal/BindingChip";
import { buildHubUrl, fromHubState, hubDepth } from "../terminal/hub/termHub";
import { takeFirstPrompt } from "../terminal/hub/firstPromptStash";
import { HubFrame } from "../terminal/hub/HubFrame";
import TermSwitcher from "../terminal/switcher/TermSwitcher";
import { TermRestartContext } from "../terminal/TermRestartContext";
import { useHubRowActions } from "../terminal/hub/useHubActions";
import { rowActions } from "../terminal/hub/hubActions";
import { joinHub } from "../terminal/hub/termHub";
import { useTermPrefs } from "../terminal/hub/useTermPrefs";
import { useTermTitle } from "../terminal/useTermTitle";
import { clearPool, forgetMissing } from "../terminal/enginePool";
import type { TermRow } from "../api/terms";
import { CommandsButton } from "../terminal/commands/palette/CommandsButton";

const TerminalPanel = lazy(() => import("../terminal/TerminalPanel.lazy"));

/** A just-launched term whose row may not be listed yet (navigation state). */
type LaunchHint = { id: string; harness: string };

function launchHint(state: unknown): LaunchHint | undefined {
  const l = (state as { launched?: { id?: unknown; harness?: unknown } } | null)?.launched;
  return l && typeof l.id === "string" && typeof l.harness === "string"
    ? { id: l.id, harness: l.harness }
    : undefined;
}

/** TIDY2: a row stand-in while only a launch hint exists (Restart is then not offered). */
function placeholderRow(id: string, harness: string): TermRow {
  return {
    id,
    harness,
    cwd: "",
    started_unix: 0,
    resume_sid: null,
    pane_pid: 0,
    cols: 0,
    rows: 0,
    bracket_paste_flag: false,
    pane_dead: false,
    exit_code: null,
    grid_owner: null,
    conf_version: 0,
    anchor_pid: null,
    stale: false,
  };
}

const NOOP = (): void => {};
const ASSUME_ENDED = { assumeEnded: true } as const;

/**
 * TIDY2: provides the ended card's Restart: the hub row's own restart path (resume the
 * same session in the same cwd, carry the label/pin, kill the old row). Always rendered
 * at the same tree position (so the panel never remounts when the row appears); with no
 * row it provides nothing and the card offers no Restart. The context value keeps its
 * identity until the row, the prefs or the launch state change, so the panel subtree is
 * not handed a new object on every render of the route.
 */
function TermRestartHost({
  row,
  termId,
  harness,
  children,
}: {
  row: TermRow | undefined;
  termId: string;
  harness: string;
  children: ReactElement;
}): ReactElement {
  const prefs = useTermPrefs();
  const hubRow = useMemo(() => joinHub([row ?? placeholderRow(termId, harness)], [], prefs)[0]!, [row, termId, harness, prefs]);
  const { restart, busy } = useHubRowActions(hubRow, NOOP, ASSUME_ENDED);
  const hasRow = row !== undefined;
  const value = useMemo(() => {
    if (!hasRow) return null;
    const plan = rowActions({ ...hubRow, term: { ...hubRow.term, pane_dead: true } }).restart;
    return { run: () => void restart(), busy, why: plan.ok ? null : plan.why };
  }, [hasRow, hubRow, restart, busy]);
  return <TermRestartContext.Provider value={value}>{children}</TermRestartContext.Provider>;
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
  const row = termId ? terms.find((t) => t.id === termId) : undefined;
  // The terminals this tab keeps open go when their rows leave the list (ended and removed, or restarted
  // under a new id), and all of them when access is lost. The one on screen is kept until the reader leaves
  // it: hence again on a switch, and on the way out.
  const listed = !isLoading && !isError;
  useEffect(() => {
    if (!listed) return;
    const forget = (): void => forgetMissing(new Set(terms.map((t) => t.id)));
    forget();
    return forget;
  }, [listed, terms, termId]);
  const refused = identity !== null && identity.terminal_admitted !== true;
  useEffect(() => {
    if (refused) clearPool();
  }, [refused]);
  // TIDY2: remembered per id, so a Restart that lands on a NEW id still honours its launch hint.
  const seenId = useRef<string | null>(null);
  if (row) seenId.current = row.id;
  // The launch hint is consumed once: remembered here, then cleared from
  // history.state so a reload cannot resurrect a panel for a dead id.
  const hintRef = useRef<LaunchHint | undefined>(undefined);
  const stateHint = launchHint(location.state);
  if (stateHint) hintRef.current = stateHint;
  // The same launch tells the panel to fit its grid to this window once (the panel checks that the
  // terminal really is new). It holds for the launched terminal only until the reader leaves it.
  const launchedRef = useRef<string | undefined>(undefined);
  if (stateHint) launchedRef.current = stateHint.id;
  else if (launchedRef.current !== termId) launchedRef.current = undefined;
  const hint = hintRef.current;
  const hinted = termId !== null && hint?.id === termId && seenId.current !== termId ? hint : undefined;
  const hasStateHint = stateHint !== undefined;
  useEffect(() => {
    if (hasStateHint) void navigate({ pathname: location.pathname, search: location.search, hash: location.hash }, { replace: true, state: hubDepth(location.state) > 0 ? fromHubState(hubDepth(location.state)) : null });
  }, [hasStateHint, navigate, location.pathname, location.search, location.hash, location.state]);
  // HUBPROMPT: the launch dialog's first prompt, consumed once (an effect, so a
  // dev double-render cannot eat it); a reload or a second visit gets none.
  const [first, setFirst] = useState<{ id: string; text: string } | null>(null);
  useEffect(() => {
    const text = termId ? takeFirstPrompt(termId) : undefined;
    if (termId && text !== undefined) setFirst({ id: termId, text });
  }, [termId]);
  const harness = row?.harness ?? hinted?.harness ?? "terminal";
  const base = row ? cwdBase(row.cwd) : "";
  // TERMUI: the terminal's automatic name (the one the hub, the switcher and the title bar show),
  // read off the shared caches.
  const named = useTermTitle(termId ?? "");
  const autoName = named !== null && named.source !== "fallback" ? named.title : null;

  // The tab title names the terminal while it is open, through the shared
  // title module (so the attention prefix composes): its automatic name when it
  // has one, else harness and directory. Null until the row or the launch hint
  // exists, which falls back to "kb".
  let tabTitle: string | null = null;
  if (autoName !== null) tabTitle = `${autoName} · ${harness} — terminal`;
  else if (row || hinted) tabTitle = base ? `${harness} · ${base} — terminal` : `${harness} — terminal`;
  useDocumentTitle(tabTitle, { bare: true });

  const retry = (): void => void qc.invalidateQueries({ queryKey: ["terms"] });
  // PHUI-TERM: the phone More sheet's End row. The host keeps the confirm and the kill (one home, #30): the
  // sheet only asks. Always called (hooks), offered only where a confirm host exists.
  const endCtl = useEndTerm(retry);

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
  if (termId === null) return notFound("Not a terminal id");
  if (!row && !hinted) {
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
  const sessionId = b.presumed ? undefined : b.sid;
  // DK-TERM-A: the desktop End is a row of the panel's More menu (the phone's is the More sheet's last row):
  // both ask this host through `onRequestEnd`, which keeps the one confirm and the one kill (#30).
  const endTarget = { termId, harness, cwd: row?.cwd, stale: row?.stale === true, ended: row?.pane_dead === true };
  // A landscape phone (wide, but the panel is the phone one) keeps the shell bar's End exactly as before: its
  // DOM is not part of this unit. A desktop panel has no shell bar and no TerminalControls at all.
  const landscapePhoneControls =
    phonePanel && !narrow ? <TerminalControls target={endTarget} onEnded={retry} /> : undefined;
  const requestEnd = endCtl.available ? (): void => void endCtl.end(endTarget) : undefined;
  // The panel asked to go. Whether its terminal stays open is the panel's to say (`TerminalPanelProps.onClose`).
  const close = (): void => {
    // HUBPHONE: on a phone, an entry reached from the hub pops straight back to it (depth counts the
    // switches too); anything else leaves as before: its session page, else the hub (replace).
    if (narrow) {
      const depth = hubDepth(location.state);
      if (depth > 0) return void navigate(-depth);
      return void navigate(sessionId ? `/sessions/${encodeURIComponent(sessionId)}` : buildHubUrl({}), { replace: true });
    }
    void navigate(sessionId ? `/sessions/${encodeURIComponent(sessionId)}` : "/sessions", { replace: true });
  };

  return (
    <HubFrame termId={termId}>
      <TermShell key={termId} termId={termId} harness={harness} sid={b.sid} presumed={b.presumed} cwd={b.cwd} toolbarInHeader={!narrow} header={landscapePhoneControls}>
        <Suspense fallback={<StateCard kind="loading" title="Loading terminal" reason={harness} />}>
          <TermRestartHost row={row} termId={termId} harness={harness}>
            <TerminalPanel
              termId={termId}
              sid={b.sid ?? ""}
              harness={harness}
              initialInput={first?.id === termId ? first.text : undefined}
              fitOnOpen={launchedRef.current === termId}
              onClose={close}
              headerActions={
                <>
                  {b.presumed ? <BindingChip /> : null}
                  {phonePanel ? null : <CommandsButton termId={termId} harness={harness} />}
                  <TermSwitcher currentId={termId} iconOnly />
                </>
              }
              switcher={<TermSwitcher currentId={termId} iconOnly sheet />}
              binding={b.presumed ? <BindingChip /> : undefined}
              onRequestEnd={requestEnd}
              endRemove={endTarget.ended || endTarget.stale}
              endPending={endCtl.pending}
            />
          </TermRestartHost>
        </Suspense>
      </TermShell>
    </HubFrame>
  );
}
