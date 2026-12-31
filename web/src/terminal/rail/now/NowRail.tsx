// RAILNOW — the Now tab of the terminal's right panel: one calm column of
// labelled sections (needs-you, activity, latest answer, asks for you, sibling
// terminals, session stats), each from data the page already holds and
// each stating its freshness. A verified session leads with its pulse, the same
// facts as graphics (NowPulse). Every string from a session or slate is a text
// node. No xterm import, no new stream and no timer that fetches (the one
// client tick only re-words "4m ago" labels). Model, context, cost and branch
// are not listed here: they stand in the title bar. The prompt queue is PQUI's: the
// last section is its empty seam.

import { Fragment, useMemo, type MouseEvent, type ReactElement } from "react";
import { Link, useNavigate } from "react-router-dom";
import { StateCard } from "@kb/ui/StateCard";
import { useLiveSessions } from "../../../hooks/useLiveSessions";
import { useConversation } from "../../../hooks/useConversation";
import { useDocsDoor } from "../../../lib/projectHere";
import { useNowTick } from "../../../hooks/useNowTick";
import { useSnoozedRows } from "../../../hooks/useSnoozedRows";
import { useSessionCard } from "../../../hooks/useSessionCard";
import { useSlateBoard } from "../../../hooks/useSlates";
import { useTerms } from "../../useTerms";
import { useTermAttention } from "../../notify/attention";
import { focusOnOpen } from "../../focusIntent";
import { BACKGROUND_WORK_LINE } from "../../hub/activity";
import { PresumedCaption } from "../../BindingChip";
import { useTermProject } from "../../useTermProject";
import { openTerminal } from "../../split/splitPage";
import { AgentsLine, agentsLineParts } from "../../agents/AgentsLine";
import { usePhonePanel } from "../../../hooks/useIsMobile";
import { NO_AGENTS, useTermAgents, type TermAgents } from "../../../hooks/useTermAgents";
import { isWorkingRow } from "../../convview/convState";
import { UNSURE_WORDS, moreWords, rowAsks } from "../../needs/askFacts";
import { asksPermission } from "../../needs/needsYou";
import { PermissionCard } from "../../../components/permission/PermissionCard";
import { factsOfRow, type PermissionFacts } from "../../../lib/permissionWords";
import { useTermRail } from "../context";
import { BrowserLine } from "../../browser/BrowserDoor";
import { isOpenAsk, splitAsks } from "../board/boardRows";
import { AFTER_FIRST_CAPTURE, buildNow, type NeedsView, type NowSection } from "./nowModel";
import { NowPulse } from "./NowPulse";
import { OmpChecklist } from "./OmpChecklist";
import { NowQueueSeam } from "./NowQueueSeam";
import "./nowRail.css";

const NEEDS_LABEL: Record<NeedsView["kind"], string> = {
  permission: "Permission needed",
  question: "A question is waiting",
  plan: "A plan awaits approval",
  waiting: "Waiting for you",
};

function Head({
  title,
  fresh,
  id,
  action,
}: {
  title: string;
  fresh: string;
  id: string;
  action?: ReactElement | null;
}): ReactElement {
  return (
    <header className="kb-nowrail__sechead">
      <h3 className="kb-panel__title">{title}</h3>
      {fresh !== "" ? (
        <span className="kb-nowrail__fresh" data-testid={`now-fresh-${id}`}>
          {fresh}
        </span>
      ) : null}
      {action ?? null}
    </header>
  );
}

/** AGENTSUI: the live agents of the terminal's verified session, for the Activity section; none for a guessed one. */
interface LiveAgents {
  phone: boolean;
  agents: TermAgents;
  nowMs: number;
}

function Body({
  s,
  live,
  permission,
  onOpen,
  onOpenBoard,
}: {
  s: NowSection;
  /** PERMCARD: the facts of the permission that is asked; null for any other question. */
  permission: PermissionFacts | null;
  live: LiveAgents;
  onOpen: (e: MouseEvent, termId: string) => void;
  onOpenBoard?: () => void;
}): ReactElement | null {
  switch (s.id) {
    case "needs":
      return (
        <div className="kb-nowrail__needs" data-testid="now-needs-body" data-kind={s.needs.kind}>
          <p className="kb-nowrail__lead">
            {s.needs.unsure ? UNSURE_WORDS : NEEDS_LABEL[s.needs.kind]}
            {s.needs.tool && permission === null ? <span className="kb-nowrail__tool"> {s.needs.tool}</span> : null}
            {s.needs.more !== undefined ? <span className="kb-nowrail__age"> {moreWords(s.needs.more)}</span> : null}
            {s.needs.since ? <span className="kb-nowrail__age" data-testid="now-needs-age"> {s.needs.since}</span> : null}
          </p>
          {/* With nothing else known the lead already says "Waiting for you". */}
          {permission !== null ? (
            <PermissionCard facts={permission} answers={[]} text={{ testId: "now-needs-text" }} />
          ) : (s.needs.kind === "waiting" || s.needs.unsure) && s.needs.textSource === "default" ? null : (
            <p className="kb-nowrail__q" data-testid="now-needs-text" data-source={s.needs.textSource}>
              {s.needs.text}
            </p>
          )}
          {s.needs.lastLine ? (
            <p className="kb-nowrail__muted" data-testid="now-needs-last">
              {s.needs.lastLine}
            </p>
          ) : null}
        </div>
      );
    case "activity": {
      const a = s.activity;
      // The agents line says more than their number does, so it takes the number's place while there is one.
      const listed = agentsLineParts(live.agents, live.nowMs) !== null;
      const line = agentsLineParts(live.agents, live.nowMs, true) !== null || a.savedAgents > 0;
      const bg = a.background;
      const agentWords = bg !== null && bg.agent > 0 && !listed;
      const counted = bg === null ? 0 : (listed ? 0 : bg.agent) + bg.shell + bg.other;
      if (!a.lastTool && !bg && !line) {
        return <p className="kb-nowrail__none">Nothing reported yet.</p>;
      }
      return (
        <ul className="kb-nowrail__list" role="list">
          {a.lastTool ? (
            <li data-testid="now-last-tool">
              Last tool started: {a.lastTool.name}
              {a.lastTool.since ? ` (${a.lastTool.since})` : ""}
            </li>
          ) : null}
          {bg && counted > 0 ? (
            <li data-testid="now-background">
              {agentWords ? BACKGROUND_WORK_LINE : "Background:"}
              {/* The words and the counts are two things; "Background:" already ends in a colon. */}
              {bg.shell > 0 ? `${agentWords ? " ·" : ""} ${bg.shell} shell` : ""}
              {bg.other > 0 ? `${agentWords ? " ·" : ""} ${bg.other} other` : ""}
            </li>
          ) : null}
          <li className="kb-nowrail__agents">
            <AgentsLine agents={live.agents} phone={live.phone} background={bg?.agent ?? 0} always saved={a.savedAgents} />
          </li>
        </ul>
      );
    }
    case "answer":
      return s.pending ? (
        <p className="kb-nowrail__none" data-testid="now-answer-pending">
          {s.text}
        </p>
      ) : (
        <p className="kb-nowrail__answer" data-testid="now-answer">
          {s.text}
        </p>
      );
    case "asks":
      return s.open.length === 0 ? (
        <p className="kb-nowrail__none" data-testid="now-asks-none">
          None open.
        </p>
      ) : (
        <div>
          <p className="kb-nowrail__lead" data-testid="now-asks-count">
            {s.open.length} open {s.open.length === 1 ? "ask" : "asks"} for you.
            {onOpenBoard ? null : " Open the Board tab to answer."}
          </p>
          <ul className="kb-nowrail__list" role="list">
            {s.open.map((c) => (
              <li key={c.seq} data-testid="now-ask">
                {c.line}
              </li>
            ))}
          </ul>
        </div>
      );
    case "siblings":
      return s.siblings.length === 0 ? (
        <p className="kb-nowrail__none" data-testid="now-siblings-none">
          No other terminals on this project.
        </p>
      ) : (
        <ul className="kb-nowrail__list" role="list">
          {s.siblings.map((x) => (
            <li key={x.id}>
              <button
                type="button"
                className="kb-nowrail__sib"
                data-testid="now-sibling"
                data-term={x.id}
                data-mark={x.mark ?? undefined}
                onClick={(e) => onOpen(e, x.id)}
              >
                <span className="kb-nowrail__sibtitle" dir="auto">
                  {x.title}
                </span>
                <span className="kb-nowrail__muted">
                  {x.harness} - {x.state}
                  {x.mark === "asks" ? " - asking" : x.mark === "finished" ? " - finished" : ""}
                </span>
              </button>
            </li>
          ))}
        </ul>
      );
    case "stats":
      return s.stats.rows.length === 0 ? (
        <p className="kb-nowrail__none" data-testid="now-stats-none">
          {s.stats.pending ? AFTER_FIRST_CAPTURE : `Stats unavailable${s.stats.reason ? `: ${s.stats.reason}` : ""}.`}
        </p>
      ) : (
        <dl className="kb-nowrail__stats" data-testid="now-stats">
          {s.stats.rows.map((r) => (
            <div key={r.id} className="kb-nowrail__stat" data-stat={r.id}>
              <dt>{r.label}</dt>
              <dd>
                {r.value}
                {r.source ? <span className="kb-nowrail__muted"> ({r.source})</span> : null}
              </dd>
            </div>
          ))}
        </dl>
      );
    case "queue":
      return null;
  }
}

export function NowRail(): ReactElement {
  const { termId, harness, sid, presumed, selectTab } = useTermRail();
  const navigate = useNavigate();
  const nowMs = useNowTick(30_000);
  const docs = useDocsDoor("terminal", termId);
  const { rows: live } = useLiveSessions();
  const row = sid ? (live.find((r) => r.session_id === sid) ?? null) : null;
  // The row the badge counts: none while the session is snoozed.
  const { attentionRows } = useSnoozedRows(live);
  const needsRow = sid ? (attentionRows.find((r) => r.session_id === sid) ?? null) : null;
  const { card } = useSessionCard(sid ?? "");
  // The conversation is only needed to word a pending question: skip the read
  // unless the session is blocked (the Conversation tab shares the same key).
  const conv = useConversation(rowAsks(needsRow) && !presumed ? sid : undefined);
  // BINDFIX: the project is the folder's, a verified session's, or the cwd's name (never a presumed session's).
  const { project } = useTermProject();
  const { board } = useSlateBoard(project ?? "");
  const { terms, isError } = useTerms();
  const marks = useTermAttention();
  const phone = usePhonePanel();
  const working = isWorkingRow(row ?? undefined);
  // The daemon answers for a verified binding only: a guessed session is not asked about.
  const verified = presumed ? undefined : sid;
  const agents = useTermAgents(termId, verified, { working, background: row?.background?.agent ?? 0 });

  const asks = useMemo(() => (board ? splitAsks(board.sections.ask).forYou.filter(isOpenAsk) : null), [board]);
  const nowUnix = Math.floor(nowMs / 1000);
  const model = useMemo(
    () =>
      buildNow({
        termId,
        sid,
        row,
        needsRow,
        card,
        conv: conv.data?.kind === "ok" ? conv.data.conversation : null,
        asks,
        terms,
        termsOk: !isError,
        live,
        marks,
        presumed,
        nowUnix,
      }),
    [termId, sid, row, needsRow, card, conv.data, asks, terms, isError, live, marks, presumed, nowUnix],
  );

  const permission = useMemo(() => (needsRow !== null && asksPermission(needsRow) ? factsOfRow(needsRow, needsRow.harness) : null), [needsRow]);

  const open = (e: MouseEvent, id: string): void => {
    focusOnOpen(e, id);
    openTerminal(navigate, id);
  };

  return (
    <div className="kb-nowrail" data-testid="now-rail" data-linked={model.linked ? "1" : "0"}>
      {presumed ? <PresumedCaption className="kb-nowrail__muted" /> : null}
      {!model.linked ? (
        <StateCard kind="empty" size="inline" title="Not linked to a session yet" reason="The prompt queue works from this terminal's folder; the rest appears once a session reports in." />
      ) : null}
      {sid && !presumed ? <NowPulse sid={sid} row={row} card={card} nowUnix={nowUnix} /> : null}
      <BrowserLine termId={termId} />
      {model.sections.map((s) => (
        <Fragment key={s.id}>
          {s.id === "activity" && harness === "omp" && sid && !presumed ? <OmpChecklist termId={termId} sid={sid} row={row} /> : null}
          {s.id === "queue" ? (
            <NowQueueSeam />
          ) : (
            <section className="kb-nowrail__section" data-testid={`now-sec-${s.id}`} aria-label={s.title}>
              <Head
                id={s.id}
                title={s.title}
                fresh={s.fresh}
                action={
                  // VIS2: the door to the Board is a quiet link on the section's header row.
                  s.id === "asks" && s.open.length > 0 && selectTab ? (
                    <button type="button" className="kb-nowrail__link" data-testid="now-open-board" onClick={() => selectTab("board")}>
                      Open in Board
                    </button>
                  ) : null
                }
              />
              <Body s={s} permission={permission} live={{ phone, agents: verified ? agents : NO_AGENTS, nowMs }} onOpen={open} onOpenBoard={selectTab ? () => selectTab("board") : undefined} />
            </section>
          )}
        </Fragment>
      ))}
      {/* At the end: its answer can come after the rest, and nothing above it moves. */}
      {docs ? (
        <p className="kb-nowrail__docs">
          <Link to={docs.to} title={docs.title} data-testid="now-project-docs">
            {docs.text}
          </Link>
        </p>
      ) : null}
    </div>
  );
}
