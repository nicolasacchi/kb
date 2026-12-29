// RAILNOW — the Now tab of the terminal's right panel: one calm column of
// labelled sections (needs-you, activity, status, latest answer, asks for you,
// sibling terminals, session stats), each from data the page already holds and
// each stating its freshness. A verified session leads with its pulse, the same
// facts as graphics (NowPulse). Every string from a session or slate is a text
// node. No xterm import, no new stream and no timer that fetches (the one
// client tick only re-words "4m ago" labels). The prompt queue is PQUI's: the
// last section is its empty seam.

import { Fragment, useMemo, type MouseEvent, type ReactElement } from "react";
import { useNavigate } from "react-router-dom";
import { StateCard } from "@kb/ui/StateCard";
import { useLiveSessions } from "../../../hooks/useLiveSessions";
import { useConversation } from "../../../hooks/useConversation";
import { useNowTick } from "../../../hooks/useNowTick";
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
import { agentNames, foldName } from "../../agents/agentsModel";
import { usePhonePanel } from "../../../hooks/useIsMobile";
import { useTermAgents, type TermAgents } from "../../../hooks/useTermAgents";
import { isWorkingRow } from "../../convview/convState";
import { useTermRail } from "../context";
import { isOpenAsk, splitAsks } from "../board/boardRows";
import { AFTER_FIRST_CAPTURE, buildNow, type NeedsView, type NowSection, type SubagentRow } from "./nowModel";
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

/**
 * NOWSUB: the subagents line as a native disclosure (collapsed by default,
 * open state is the browser's own, nothing persisted). Read-only text nodes
 * from the card already fetched; no links, no buttons, no fetch on open.
 */
function Subagents({ count, rows, hidden }: { count: number; rows: SubagentRow[]; hidden: number }): ReactElement {
  if (rows.length === 0) {
    return (
      <>
        <span data-testid="now-subagents">Subagents: {count}</span>
        {hidden > 0 ? (
          <span className="kb-nowrail__subs-more" data-testid="now-subagents-more">
            {" "}
            and {hidden} more (not listed)
          </span>
        ) : null}
      </>
    );
  }
  return (
    <details className="kb-nowrail__subs">
      <summary className="kb-nowrail__subs-sum" data-testid="now-subagents">
        Subagents: {count}
      </summary>
      <ul className="kb-nowrail__subs-list" role="list" data-testid="now-subagent-list">
        {rows.map((r) => (
          <li key={r.id} className="kb-nowrail__subs-row" data-testid="now-subagent-row" data-state={r.state}>
            <span className="kb-nowrail__subs-name">{r.label}</span>
            <span className="kb-nowrail__subs-meta">
              {r.harness} · {r.state} as of last capture · {r.tools} {r.tools === 1 ? "tool call" : "tool calls"}
              {r.files > 0 ? ` · ${r.files} ${r.files === 1 ? "file" : "files"} edited` : ""}
            </span>
            {r.errors > 0 ? (
              <span className="kb-nowrail__subs-err" data-testid="now-subagent-errors">
                {r.errors} {r.errors === 1 ? "error" : "errors"}
              </span>
            ) : null}
          </li>
        ))}
        {hidden > 0 ? (
          <li className="kb-nowrail__subs-more" data-testid="now-subagents-more">
            and {hidden} more (not listed)
          </li>
        ) : null}
      </ul>
    </details>
  );
}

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
      <h3 className="kb-nowrail__h">{title}</h3>
      {fresh !== "" ? (
        <span className="kb-nowrail__fresh" data-testid={`now-fresh-${id}`}>
          {fresh}
        </span>
      ) : null}
      {action ?? null}
    </header>
  );
}

/** AGENTSUI: the live agents of the terminal's verified session, for the Activity section. */
interface LiveAgents {
  termId: string;
  sid: string;
  phone: boolean;
  working: boolean;
  agents: TermAgents;
  nowMs: number;
}

function Body({
  s,
  live,
  onOpen,
  onOpenBoard,
}: {
  s: NowSection;
  live: LiveAgents | null;
  onOpen: (e: MouseEvent, termId: string) => void;
  onOpenBoard?: () => void;
}): ReactElement | null {
  switch (s.id) {
    case "needs":
      return (
        <div className="kb-nowrail__needs" data-testid="now-needs-body" data-kind={s.needs.kind}>
          <p className="kb-nowrail__lead">
            {NEEDS_LABEL[s.needs.kind]}
            {s.needs.tool ? <span className="kb-nowrail__tool"> {s.needs.tool}</span> : null}
            {s.needs.since ? <span className="kb-nowrail__age" data-testid="now-needs-age"> {s.needs.since}</span> : null}
          </p>
          {/* With nothing else known the lead already says "Waiting for you". */}
          {s.needs.kind === "waiting" && s.needs.textSource === "default" ? null : (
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
      // The agents line says more than their number does, so it takes the number's place while there is one. A
      // captured subagent that it lists is not counted a second time.
      const listed = live !== null && agentsLineParts(live.agents, live.nowMs) !== null;
      const names = agentNames(listed ? live.agents.answer : null);
      const rows = names.size === 0 ? a.subagentRows : a.subagentRows.filter((r) => !names.has(foldName(r.label)));
      const captured = a.subagents === null ? 0 : a.subagents - (a.subagentRows.length - rows.length);
      const bg = a.background;
      const agentWords = bg !== null && bg.agent > 0 && !listed;
      const counted = bg === null ? 0 : (listed ? 0 : bg.agent) + bg.shell + bg.other;
      if (!a.lastTool && !bg && a.subagents === null && !listed) {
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
          {live !== null ? (
            <li className="kb-nowrail__agents">
              <AgentsLine
                key={`${live.termId} ${live.sid}`}
                termId={live.termId}
                sid={live.sid}
                phone={live.phone}
                working={live.working}
                agents={live.agents}
                background={bg?.agent ?? 0}
                outside
              />
            </li>
          ) : null}
          {captured > 0 ? (
            <li>
              <Subagents count={captured} rows={rows} hidden={a.subagentsHidden} />
            </li>
          ) : null}
        </ul>
      );
    }
    case "status":
      return s.chips.length === 0 ? (
        <p className="kb-nowrail__none">No status reported.</p>
      ) : (
        <ul className="kb-nowrail__chips" role="list">
          {s.chips.map((c) => (
            <li key={c.id} className="kb-nowrail__chip" data-chip={c.id} title={c.title} dir={c.id === "branch" ? "auto" : undefined}>
              {c.label}
              {/* The title is pointer-only: the same words, read after the value. */}
              <span className="kb-nowrail__sr">{`, ${c.title}`}</span>
            </li>
          ))}
        </ul>
      );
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
  const { rows: live } = useLiveSessions();
  const row = sid ? (live.find((r) => r.session_id === sid) ?? null) : null;
  const { card } = useSessionCard(sid ?? "");
  // The conversation is only needed to word a pending question: skip the read
  // unless the session is blocked (the Conversation tab shares the same key).
  const conv = useConversation(row?.blocked && !presumed ? sid : undefined);
  // BINDFIX: the project is the card's, or the terminal's own cwd (never a presumed session's).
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
    [termId, sid, row, card, conv.data, asks, terms, isError, live, marks, presumed, nowUnix],
  );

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
              <Body s={s} live={verified ? { termId, sid: verified, phone, working, agents, nowMs } : null} onOpen={open} onOpenBoard={selectTab ? () => selectTab("board") : undefined} />
            </section>
          )}
        </Fragment>
      ))}
    </div>
  );
}
