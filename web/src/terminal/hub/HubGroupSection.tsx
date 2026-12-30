// TERMUI — one project on the Terminals page: a header that says how the
// project is doing (its most urgent state as mark and word, then the count of
// terminals per state), its running terminals, and its completed terminals
// folded underneath. A project with nothing running shows its completed
// terminals at once.

import type { ReactElement } from "react";
import { Link } from "react-router-dom";
import { Icon } from "@kb/ui/icons";
import { StateMark } from "@kb/ui/StateMark";
import { ManyAll } from "../many/ManyRow";
import type { SlateSummary } from "../../api/slateTypes";
import { questionsForYouOn } from "../../lib/slateLanes";
import { questionsText } from "./boards";
import { HubItem } from "./HubItem";
import { groupSummary, type HubGroup } from "./hubGroups";
import { RUN_LABEL } from "./runState";

export function HubGroupSection({
  group,
  now,
  phone,
  onBusy,
  board = null,
}: {
  group: HubGroup;
  /** The project's open board, when it is certain which one that is (`boardOf`). */
  board?: SlateSummary | null;
  /** Epoch milliseconds, the page's clock tick. */
  now: number;
  phone: boolean;
  onBusy: (id: string, busy: boolean) => void;
}): ReactElement {
  const { project, live, ended, run } = group;
  return (
    <section className="kb-hub__group" data-testid="hub-group" data-project={project} data-run={run} aria-label={project}>
      <header className="kb-hub__group-head">
        <div className="kb-hub__group-title">
          <Icon.Folder className="kb-hub__group-icon" aria-hidden="true" width={16} height={16} />
          <h2 className="kb-hub__group-name" dir="auto">
            {project}
          </h2>
        </div>
        <span className="kb-hub__group-run" data-run={run} data-testid="hub-group-run">
          {/* The word beside the mark is the name: one announcement, not two. The mark is still:
              it repeats a state its rows already show in motion, one moving mark per terminal. */}
          <span className="kb-hub__group-mark" aria-hidden="true">
            <StateMark state={run} size="md" still />
          </span>
          {RUN_LABEL[run]}
        </span>
        <span className="kb-hub__group-sum" data-testid="hub-group-summary">
          {groupSummary(group.counts)}
        </span>
        {board === null ? null : <BoardLink board={board} />}
        <ManyAll project={project} rows={live} />
      </header>
      {live.length > 0 ? (
        <ul className="kb-hub__list" data-testid="hub-group-live">
          {live.map((r) => (
            <HubItem key={r.term.id} row={r} now={now} phone={phone} onBusy={onBusy} />
          ))}
        </ul>
      ) : null}
      {ended.length > 0 ? (
        // `open` only moves when the project gains or loses its last running terminal; in between
        // the operator's own toggle stands.
        <details className="kb-hub__ended" data-testid="hub-group-ended" open={live.length === 0}>
          <summary>
            {phone ? <Icon.Chevron className="kb-hub__chev" aria-hidden="true" width={14} height={14} /> : null}
            Ended ({ended.length})
          </summary>
          <ul className="kb-hub__list">
            {ended.map((r) => (
              <HubItem key={r.term.id} row={r} now={now} phone={phone} onBusy={onBusy} />
            ))}
          </ul>
        </details>
      ) : null}
    </section>
  );
}

/** Said with its own number only when that board asks the operator something. */
function BoardLink({ board }: { board: SlateSummary }): ReactElement {
  const n = questionsForYouOn(board);
  return (
    <Link
      to={`/slates/${encodeURIComponent(board.slug)}`}
      className="kb-hub__board"
      data-testid="hub-board"
      aria-label={n > 0 ? `Board, ${board.slug}, ${questionsText(n)}` : `Board, ${board.slug}`}
      title="What the sessions of this project wrote for each other"
    >
      Board{n > 0 ? <span aria-hidden="true">&nbsp;{n}</span> : null}
    </Link>
  );
}
