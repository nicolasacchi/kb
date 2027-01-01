// TERMUI — one project on the Terminals page: a header that says how the
// project is doing (its most urgent state as mark and word, then the count of
// terminals per state), its running terminals, and its completed terminals
// folded underneath. A project with nothing running shows its completed
// terminals at once. A named group (`groups/`) is drawn the same, with its own
// icon and a menu; its rows say their project. Its running rows can be put in
// an order of the operator's own (`order/`), and so can the headings: by the mouse,
// the keys or the menu.

import { useContext, useEffect, useMemo, useRef, useState, type ReactElement } from "react";
import { useQueryClient } from "@tanstack/react-query";
import { Link } from "react-router-dom";
import { Icon } from "@kb/ui/icons";
import { InlineNameField } from "@kb/ui/InlineNameField";
import { StateMark } from "@kb/ui/StateMark";
import { toast } from "../../lib/toast";
import { GroupMenu } from "../groups/GroupMenu";
import { changeGroup, groupRefusal } from "../groups/groupMoves";
import { groupNameIssue } from "../groups/groupPlace";
import { ManyAll } from "../many/ManyRow";
import { OrderMenu } from "../order/OrderMenu";
import { BlockOrderContext } from "../order/useBlockOrder";
import { ORDER_KEYS, RowOrderContext, useRowOrder } from "../order/useRowOrder";
import type { SlateSummary } from "../../api/slateTypes";
import { questionsForYouOn } from "../../lib/slateLanes";
import { questionsText } from "./boards";
import { HubItem } from "./HubItem";
import { groupSummary, type HubGroup } from "./hubGroups";
import { RUN_LABEL } from "./runState";
import { useSwitchRows } from "./useSwitchRows";

/** The name of a named group as a field; a refused name stays in it. */
function RenameGroup({
  id,
  name,
  onBusy,
  onDone,
}: {
  id: string;
  name: string;
  onBusy: (id: string, busy: boolean) => void;
  onDone: () => void;
}): ReactElement {
  const qc = useQueryClient();
  // A phone's New session button steps aside while the field is open.
  useEffect(() => {
    onBusy(`group:${id}`, true);
    return () => onBusy(`group:${id}`, false);
  }, [id, onBusy]);
  const save = (next: string): void => {
    if (next === name) {
      onDone();
      return;
    }
    changeGroup(qc, id, { name: next }).then(onDone, (e: unknown) => toast.err(`Not renamed: ${groupRefusal(e)}`));
  };
  return (
    <InlineNameField
      label={`New name of the group ${name}`}
      defaultValue={name}
      className="kb-hub__group-field"
      validate={groupNameIssue}
      onConfirm={save}
      onCancel={onDone}
    />
  );
}

export function HubGroupSection({
  group,
  now,
  phone,
  onBusy,
  onNew,
  board = null,
}: {
  group: HubGroup;
  /** The project's open board, when it is certain which one that is (`boardOf`). */
  board?: SlateSummary | null;
  /** Epoch milliseconds, the page's clock tick. */
  now: number;
  phone: boolean;
  onBusy: (id: string, busy: boolean) => void;
  /** New session in this named group. */
  onNew: (group: string) => void;
}): ReactElement {
  const { key, project, live, ended, run, named } = group;
  // On a phone only the menu moves a heading, as a row.
  const grip = useContext(BlockOrderContext)?.movable(key) === true && !phone;
  const [renaming, setRenaming] = useState(false);
  const head = useRef<HTMLElement | null>(null);
  const list = useRef<HTMLUListElement | null>(null);
  const all = useSwitchRows();
  const lists = useMemo(() => [live], [live]);
  const { order, onKey, handlers } = useRowOrder(list, all, lists, "li");
  const setField = (on: boolean): void => {
    setRenaming(on);
    if (!on) queueMicrotask(() => head.current?.querySelector<HTMLElement>('[data-testid="group-menu"]')?.focus());
  };
  const Mark = named === null ? Icon.Folder : Icon.Group;
  const item = { now, phone, onBusy, inGroup: named !== null };
  return (
    <section className="kb-hub__group" data-testid="hub-group" data-block={key} {...(named === null ? { "data-project": project } : { "data-group": named })} data-run={run} aria-label={named === null ? project : `Group ${project}`}>
      <header ref={head} className="kb-hub__group-head">
        {renaming && named !== null ? (
          <RenameGroup id={named} name={project} onBusy={onBusy} onDone={() => setField(false)} />
        ) : (
          <div className="kb-hub__group-title" data-block-grip="" draggable={grip || undefined}>
            <Mark className="kb-hub__group-icon" aria-hidden="true" width={16} height={16} />
            <h2 className="kb-hub__group-name" dir="auto" data-block-head="" tabIndex={grip ? 0 : undefined} aria-keyshortcuts={grip ? ORDER_KEYS : undefined}>
              {project}
            </h2>
          </div>
        )}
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
        <ManyAll project={project} rows={live} noun={named === null ? "project" : "group"} />
        {named === null ? <OrderMenu rows={live} title={project} block={key} /> : <GroupMenu id={named} now={now} phone={phone} onNew={onNew} onRename={() => setField(true)} />}
      </header>
      {live.length > 0 ? (
        <RowOrderContext value={order}>
          <ul ref={list} className="kb-hub__list" data-testid="hub-group-live" onKeyDown={onKey} {...handlers}>
            {live.map((r) => (
              <HubItem key={r.term.id} row={r} {...item} />
            ))}
          </ul>
        </RowOrderContext>
      ) : null}
      {ended.length > 0 ? (
        // `open` only moves when the group gains or loses its last running terminal; in between
        // the operator's own toggle stands.
        <details className="kb-hub__ended" data-testid="hub-group-ended" open={live.length === 0}>
          <summary>
            {phone ? <Icon.Chevron className="kb-hub__chev" aria-hidden="true" width={14} height={14} /> : null}
            Ended ({ended.length})
          </summary>
          <ul className="kb-hub__list">
            {ended.map((r) => (
              <HubItem key={r.term.id} row={r} {...item} />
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
