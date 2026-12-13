import { useMemo, type ReactNode } from "react";
import { Link } from "react-router-dom";
import { PageHeader } from "@kb/ui/PageHeader";
import { StateCard } from "@kb/ui/StateCard";
import { useDocumentTitle } from "../hooks/useDocumentTitle";
import { useDispatch } from "../hooks/useDispatch";
import { useDispatchActions } from "../hooks/useDispatchActions";
import { useIdentity } from "../hooks/useArtifactHost";
import { useNowTick } from "../hooks/useNowTick";
import { useConfirm } from "../components/ConfirmProvider";
import { approveAct, denyAct, setHandsOff, setPaused, stopChain } from "../api/dispatch";
import { needsYou, sessionToggles, threadRows } from "../lib/dispatchBoard";
import { NeedsYou } from "../components/dispatch/NeedsYou";
import { ActList } from "../components/dispatch/ActList";
import { PolicyBar } from "../components/dispatch/PolicyBar";
import "../styles/dispatch.css";

// DISP14 — the Dispatch board: WHO did WHAT to WHOM, at a glance, and the
// operator's own controls (approve/deny, pause, hands-off, stop a chain).
// Server state rides TanStack Query and is re-read when `dispatch.updated`
// arrives over the existing SSE bridge (#23/#24: no stream of its own).
// Everything shown is surfaced, never scored.
export default function DispatchBoardRoute() {
  useDocumentTitle("Dispatch");
  const data = useDispatch();
  const identity = useIdentity();
  const actions = useDispatchActions();
  const confirm = useConfirm();
  const now = useNowTick();
  // The operator routes ride the terminal-tier gate: with that tier not
  // admitted for this caller the board is read-only, and says so.
  const canAct = identity?.terminal_admitted === true;

  const needs = useMemo(() => needsYou(data.acts), [data.acts]);
  const rows = useMemo(() => threadRows(data.acts), [data.acts]);
  const toggles = useMemo(() => sessionToggles(data.acts, data.policy), [data.acts, data.policy]);

  const onStopChain = async (root: string) => {
    const ok = await confirm({
      title: `Stop chain ${root}?`,
      body: "This cancels every act in the chain that has not been delivered yet. Acts already delivered are not recalled and no terminal is closed.",
      confirmLabel: "Stop chain",
      danger: true,
    });
    if (!ok) return;
    await actions.run(`stop:${root}`, () => stopChain(root));
  };

  let body: ReactNode;
  if (data.status === "loading") {
    body = <StateCard kind="loading" title="Loading dispatch" />;
  } else if (data.status === "off") {
    body = (
      <StateCard
        kind="empty"
        title="Dispatch is off"
        reason="This daemon does not record dispatch acts. Set [dispatch] enabled = true in its config to turn it on."
      />
    );
  } else if (data.status === "denied") {
    body = (
      <StateCard
        kind="refused"
        title="Dispatch is not readable here"
        reason={`The daemon answered ${data.deniedStatus ?? 403}: this caller may not read the dispatch ledger.`}
      />
    );
  } else if (data.status === "error") {
    body = <StateCard kind="degraded" title="Could not read dispatch" reason={data.error ?? undefined} />;
  } else {
    body = (
      <>
        {!canAct && (
          <p className="kb-dispatch__readonly" role="note" data-testid="dispatch-readonly">
            Read-only: approving, denying, pausing and stopping need the terminal tier ([terminal] enabled) for this caller.
          </p>
        )}
        <PolicyBar
          policy={data.policy}
          toggles={toggles}
          canAct={canAct}
          actions={actions}
          onPause={(p) => void actions.run("pause", () => setPaused(p))}
          onHandsOff={(sid, on) => void actions.run(`hands:${sid}`, () => setHandsOff(sid, on))}
        />
        <NeedsYou
          acts={needs}
          canAct={canAct}
          actions={actions}
          now={now}
          onApprove={(id) => void actions.run(`approve:${id}`, () => approveAct(id))}
          onDeny={(id) => void actions.run(`deny:${id}`, () => denyAct(id))}
        />
        <section className="kb-dispatch__all" aria-labelledby="kb-dispatch-all-h">
          <h2 id="kb-dispatch-all-h" className="kb-dispatch__h2">
            Acts <span className="kb-dispatch__count">{rows.length}</span>
          </h2>
          {rows.length === 0 ? (
            <p className="kb-dispatch__quiet" data-testid="dispatch-empty">
              No dispatch acts yet. When an agent or you tell a session to do something, it is listed here.
            </p>
          ) : (
            <ActList rows={rows} acts={data.acts} canAct={canAct} actions={actions} onStopChain={(r) => void onStopChain(r)} now={now} />
          )}
          {data.truncated && <p className="kb-dispatch__quiet">Older acts are not shown: this lists the newest 200.</p>}
        </section>
      </>
    );
  }

  return (
    <div className="kb-dispatch" data-testid="dispatch-board">
      <PageHeader
        size="title"
        title="dispatch"
        meta={
          <Link to="/sessions" className="kb-dispatch__back">
            sessions
          </Link>
        }
        lede="Who told which session to do what. A claimed sender named itself and kb did not verify it. Stopping a chain cancels only what was not yet delivered."
      />
      {body}
    </div>
  );
}
