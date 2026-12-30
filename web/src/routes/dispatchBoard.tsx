import { useEffect, useMemo, useRef, useState, type ReactNode } from "react";
import { Link, useSearchParams } from "react-router-dom";
import { PageHeader } from "@kb/ui/PageHeader";
import { StateCard } from "@kb/ui/StateCard";
import { useDocumentTitle } from "../hooks/useDocumentTitle";
import { useDispatch, useDispatchRules } from "../hooks/useDispatch";
import { useDispatchActions, type DispatchActions } from "../hooks/useDispatchActions";
import { useKeysOffers, type KeysEntry } from "../hooks/useKeysOffers";
import { useLiveSessions } from "../hooks/useLiveSessions";
import { useIdentity } from "../hooks/useArtifactHost";
import { useNowTick } from "../hooks/useNowTick";
import { useConfirm } from "../components/ConfirmProvider";
import {
  answerQuestion,
  approveAct,
  denyAct,
  cardGone,
  revokeRule,
  setHandsOff,
  setPaused,
  stopChain,
  type DispatchRule,
} from "../api/dispatch";
import {
  chainSummaries,
  effectiveView,
  filterActs,
  getBoardView,
  setBoardView,
  needsYou,
  parseBoardFilter,
  permHeld,
  READ_ONLY_TEXT,
  sessionToggles,
  stopChainConfirmBody,
  threadRows,
  type RuleForm,
} from "../lib/dispatchBoard";
import { toast } from "../lib/toast";
import { queryClient } from "../api/queryClient";
import { ALREADY_ANSWERED } from "../terminal/needs/askFacts";
import { stillAsks } from "../terminal/needs/useAskJump";
import { AskQuestions } from "../components/dispatch/AskQuestions";
import { NeedsYou } from "../components/dispatch/NeedsYou";
import { BoardColumns } from "../components/dispatch/BoardColumns";
import { ActList } from "../components/dispatch/ActList";
import { PolicyBar } from "../components/dispatch/PolicyBar";
import { Rules } from "../components/dispatch/Rules";
import "../styles/dispatch.css";

/** The action keys (`useDispatchActions`) of the cards that answer a question; the others release a message. */
const QUESTION_CARDS: ReadonlySet<string> = new Set(["perm", "keys", "answer"]);
/** Said when a card can answer no more while its session still waits. */
const CARD_CLOSED = "This card is closed. Look at the terminal.";
/** One dialog of one session: its next one is another card. */
const blockKey = (k: KeysEntry): string => `keys:${k.offer.session_id}:${k.offer.blocked_since_unix}`;

/** The chip of the active Acts filter: session and/or chain, or just "Waiting for you". */
function filterLabel(f: { session?: string; root?: string; pending?: boolean }): string {
  const parts: string[] = [];
  if (f.pending === true) parts.push("Waiting for you");
  if (f.session !== undefined) parts.push(`Session ${f.session}`);
  if (f.root !== undefined) parts.push(f.session !== undefined ? `chain ${f.root}` : `Chain ${f.root}`);
  return parts.join(" / ");
}

// DISP14 — the Dispatch board: WHO did WHAT to WHOM, at a glance, and the
// operator's own controls (approve/deny, pause, hands-off, stop a chain).
// Server state rides TanStack Query and is re-read when `dispatch.updated`
// arrives over the existing SSE bridge (#23/#24: no stream of its own).
// Everything shown is surfaced, never scored.
export default function DispatchBoardRoute() {
  useDocumentTitle("Dispatch");
  const data = useDispatch();
  const identity = useIdentity();
  const board = useDispatchActions();
  const confirm = useConfirm();
  // A finer tick than the age labels need: the consent cards count their five minutes down.
  const now = useNowTick(10_000);
  // The operator routes ride the terminal-tier gate: with that tier not
  // admitted for this caller the board is read-only, and says so.
  const canAct = identity?.terminal_admitted === true;

  // ASKBAR: the cards whose question a press found answered already. They go at once, and nothing is an error.
  const [gone, setGone] = useState<ReadonlySet<string>>(new Set());
  const acts = useMemo(() => (gone.size === 0 ? data.acts : data.acts.filter((a) => !gone.has(a.id))), [data.acts, gone]);
  const needs = useMemo(() => needsYou(acts), [acts]);
  // DISP45: a session blocked on a permission dialog with NO hook request is offered the keys fallback. A session
  // that already has a permission card is skipped here (the hook path wins; the daemon answers null for it too).
  const live = useLiveSessions();
  // A request that is decided but did not reach its session yet is on the board still: no second card for it.
  const permSessions = useMemo(() => permHeld(data.acts, now), [data.acts, now]);
  const offers = useKeysOffers(live.rows, permSessions, canAct && data.status === "ready");
  const keys = useMemo(() => (gone.size === 0 ? offers : offers.filter((k) => !gone.has(blockKey(k)))), [offers, gone]);
  /** `actions`, where a refusal that says the question is over takes its card away. */
  const actions: DispatchActions = {
    ...board,
    run: (key, fn) =>
      board.run(key, async () => {
        try {
          return await fn();
        } catch (e) {
          const [what, id] = [key.slice(0, key.indexOf(":")), key.slice(key.indexOf(":") + 1)];
          const how = QUESTION_CARDS.has(what) ? cardGone(e) : null;
          if (how === null) throw e;
          const offer = what === "keys" ? offers.find((k) => k.offer.session_id === id) : undefined;
          // A card that is over does not mean that the question is: its hook may have left it to the terminal.
          const act = data.acts.find((a) => a.id === id);
          const sid = offer?.offer.session_id ?? act?.to?.session_id ?? act?.actor.id ?? "";
          const term = live.rows.find((r) => r.session_id === sid)?.term ?? "";
          const asks = how !== "answered" && (await stillAsks(queryClient, term, sid));
          if (asks && how === "unseen") throw e;
          toast.info(asks ? CARD_CLOSED : ALREADY_ANSWERED);
          setGone((cur) => new Set(cur).add(offer === undefined ? id : blockKey(offer)));
          throw e;
        }
      }),
  };
  // DISP43: the standing rules (null while loading or when the permission hook is off: no editor then) and the
  // pre-filled draft an "Always allow this for..." tap hands over. The draft posts nothing by itself.
  const rules = useDispatchRules(data.status === "ready");
  const [draft, setDraft] = useState<RuleForm | null>(null);
  // DISPRULEUI: the card that produced the draft, and (after Create rule) the card told its rule answers FUTURE requests.
  const [draftFrom, setDraftFrom] = useState<string | null>(null);
  const [ruleMadeFor, setRuleMadeFor] = useState<string | null>(null);
  // DISP24: `?session=` / `?root=` narrow the Acts list only (the Needs-you list is never filtered).
  const [params, setParams] = useSearchParams();
  const filter = useMemo(() => parseBoardFilter(params.toString()), [params]);
  const filtered = filter.session !== undefined || filter.root !== undefined || filter.pending === true;
  const view = useMemo(() => filterActs(data.acts, filter), [data.acts, filter]);
  const rows = useMemo(() => threadRows(view), [view]);
  // BOARDCOLS: the layout is the URL's `?view=columns`, else this browser's stored choice; the URL mirrors it.
  const layout = effectiveView(filter.view, getBoardView());
  const columns = layout === "columns";
  useEffect(() => {
    if (layout === "columns" && filter.view === undefined) {
      const next = new URLSearchParams(params);
      next.set("view", "columns");
      setParams(next, { replace: true });
    }
  }, [layout, filter.view, params, setParams]);
  const chooseView = (v: "columns" | undefined) => {
    setBoardView(v);
    const next = new URLSearchParams(params);
    if (v === "columns") next.set("view", "columns");
    else next.delete("view");
    setParams(next);
  };
  // BOARDCOLS `?act=d-N`: scroll to and highlight that act wherever it is drawn (a list row, a consent card, a card).
  const focusAct = filter.act;
  const focusKnown = focusAct === undefined || data.acts.some((a) => a.id === focusAct);
  // Known to the read but not drawn: the session/root/pending filter hides it (a pending act is always drawn).
  const focusHidden =
    focusAct !== undefined && focusKnown && !view.some((a) => a.id === focusAct) && !needs.some((a) => a.id === focusAct);
  const scrolledFor = useRef<string | null>(null);
  useEffect(() => {
    if (focusAct === undefined || data.status !== "ready") return;
    const hits = Array.from(document.querySelectorAll<HTMLElement>(`.kb-dispatch [data-act-id="${focusAct}"]`));
    for (const el of hits) el.setAttribute("data-highlight", "true");
    if (hits.length > 0 && scrolledFor.current !== focusAct) {
      scrolledFor.current = focusAct;
      hits[0].scrollIntoView?.({ block: "center" });
    }
    return () => {
      for (const el of hits) el.removeAttribute("data-highlight");
    };
  });
  const toggles = useMemo(() => sessionToggles(data.acts, data.policy), [data.acts, data.policy]);

  const clearFilter = () => {
    const next = new URLSearchParams(params);
    next.delete("session");
    next.delete("root");
    next.delete("pending");
    next.delete("act");
    setParams(next);
  };

  // No optimistic state: after the confirm the rows change only when the `dispatch.updated` re-read lands.
  const onStopChain = async (root: string) => {
    const undelivered = chainSummaries(data.acts).find((c) => c.root === root)?.undelivered ?? 0;
    const ok = await confirm({
      title: `Stop chain ${root}?`,
      body: stopChainConfirmBody(undelivered, root),
      confirmLabel: "Stop chain",
      danger: true,
    });
    if (!ok) return;
    await actions.run(`stop:${root}`, () => stopChain(root));
  };

  const onRevokeRule = async (rule: DispatchRule) => {
    const ok = await confirm({
      title: `Revoke rule ${rule.id}?`,
      body: `Requests it covered will ask you again from the next one.`,
      confirmLabel: "Revoke",
      danger: true,
    });
    if (!ok) return;
    await actions.run(`rule:revoke:${rule.id}`, () => revokeRule(rule.id));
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
    body = (
      <StateCard
        kind="degraded"
        title="Could not read dispatch"
        reason={data.error ?? undefined}
        actions={[{ label: "Try again", onClick: data.retry, key: "retry" }]}
      />
    );
  } else {
    body = (
      <>
        {data.refreshError && (
          <p className="kb-dispatch__err" role="alert" data-testid="dispatch-refresh-error">
            Dispatch could not be read again, so this may be old: {data.refreshError}{" "}
            <button type="button" className="kb-dispatch__btn kb-dispatch__btn--quiet" onClick={data.retry}>
              Try again
            </button>
          </p>
        )}
        {!canAct && (
          <p className="kb-dispatch__readonly" role="note" data-testid="dispatch-readonly">
            {READ_ONLY_TEXT}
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
        <AskQuestions
          acts={acts}
          canAct={canAct}
          actions={actions}
          now={now}
          onAnswer={(id, options) => void actions.run(`answer:${id}`, () => answerQuestion(id, options))}
        />
        {!columns && (
          <NeedsYou
            acts={needs}
            canAct={canAct}
            actions={actions}
            now={now}
            onApprove={(id, text) => void actions.run(`approve:${id}`, () => approveAct(id, text))}
            onDeny={(id) => void actions.run(`deny:${id}`, () => denyAct(id))}
            onAlwaysAllow={
              rules === null
                ? undefined
                : (form, actId) => {
                    setDraftFrom(actId);
                    setRuleMadeFor(null);
                    setDraft(form);
                  }
            }
            ruleMadeFor={ruleMadeFor !== null && needs.some((a) => a.id === ruleMadeFor) ? ruleMadeFor : undefined}
            keys={keys}
          />
        )}
        {rules !== null && (
          <Rules
            rules={rules}
            canAct={canAct}
            actions={actions}
            draft={draft}
            onDraftDone={(created) => {
              if (created && draftFrom !== null) setRuleMadeFor(draftFrom);
              setDraft(null);
              setDraftFrom(null);
            }}
            onRevoke={(r) => void onRevokeRule(r)}
            now={now}
          />
        )}
        <section className="kb-dispatch__all" aria-labelledby="kb-dispatch-all-h">
          <h2 id="kb-dispatch-all-h" className="kb-dispatch__h2">
            Acts <span className="kb-dispatch__count">{rows.length}</span>
          </h2>
          <div className="kb-dispatch__view-toggle" role="group" aria-label="Layout" data-testid="dispatch-view-toggle">
            <button
              type="button"
              className="kb-dispatch__btn kb-dispatch__btn--quiet"
              aria-pressed={!columns}
              onClick={() => chooseView(undefined)}
            >
              List
            </button>
            <button
              type="button"
              className="kb-dispatch__btn kb-dispatch__btn--quiet"
              aria-pressed={columns}
              onClick={() => chooseView("columns")}
            >
              Columns
            </button>
          </div>
          {focusAct !== undefined && !focusKnown && (
            <p className="kb-dispatch__quiet" data-testid="dispatch-act-missing">
              act {focusAct} is not in the newest 200
            </p>
          )}
          {focusHidden && (
            <p className="kb-dispatch__quiet" data-testid="dispatch-act-hidden">
              {focusAct} is hidden by this filter{" "}
              <button type="button" className="kb-dispatch__btn kb-dispatch__btn--quiet" onClick={clearFilter}>
                Show all
              </button>
            </p>
          )}
          {filtered && (
            <p className="kb-dispatch__filter" data-testid="dispatch-filter">
              <span className="kb-dispatch__chip">
                {filterLabel(filter)}
              </span>
              <button type="button" className="kb-dispatch__btn kb-dispatch__btn--quiet" aria-label="Clear filter" onClick={clearFilter}>
                Clear
              </button>
            </p>
          )}
          {columns ? (
            <BoardColumns
              acts={view}
              needs={needs}
              canAct={canAct}
              actions={actions}
              now={now}
              onApprove={(id, text) => void actions.run(`approve:${id}`, () => approveAct(id, text))}
              onDeny={(id) => void actions.run(`deny:${id}`, () => denyAct(id))}
              onAlwaysAllow={
                rules === null
                  ? undefined
                  : (form, id) => {
                      setDraftFrom(id);
                      setRuleMadeFor(null);
                      setDraft(form);
                    }
              }
              ruleMadeFor={ruleMadeFor !== null && needs.some((a) => a.id === ruleMadeFor) ? ruleMadeFor : undefined}
              keys={keys}
              focusAct={focusAct}
            />
          ) : rows.length === 0 ? (
            <p className="kb-dispatch__quiet" data-testid="dispatch-empty">
              {filtered
                ? "No dispatch acts match this filter."
                : "No dispatch acts yet. When an agent or you tell a session to do something, it is listed here."}
            </p>
          ) : (
            <ActList rows={rows} acts={view} canAct={canAct} actions={actions} onStopChain={(r) => void onStopChain(r)} now={now} />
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
        title="Dispatch"
        meta={
          <Link to="/sessions" className="kb-dispatch__back">
            All sessions
          </Link>
        }
        lede="Who told which session to do what. A claimed sender named itself and kb did not verify it. Stopping a chain cancels only what was not yet delivered."
      />
      {body}
    </div>
  );
}
