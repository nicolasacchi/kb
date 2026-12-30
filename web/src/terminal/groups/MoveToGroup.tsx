// "Move to group": where a terminal or a session stands, the groups there are, its project, and a new group. One
// press moves it and closes this; the toast that says so has the Undo. The menus of a terminal's row and of an
// open terminal open it, and so may any surface that shows a session.

import { useEffect, useId, useRef, useState, type ReactElement, type ReactNode } from "react";
import { useQueryClient } from "@tanstack/react-query";
import { Icon } from "@kb/ui/icons";
import { InlineNameField } from "@kb/ui/InlineNameField";
import type { GroupTarget } from "../../api/generated/GroupTarget";
import type { NamedGroup } from "../../api/generated/NamedGroup";
import { usePhonePanel } from "../../hooks/useIsMobile";
import { FullscreenPortal } from "../FullscreenPortal";
import { agentName } from "../harnessCaps";
import { HubSheet } from "../hub/HubSheet";
import { MOVE_GROUP_VERB } from "../moreVerbs";
import type { HubRow } from "../hub/termHub";
import { useSwitchRows } from "../hub/useSwitchRows";
import { changeGroup, focusRowMenu, groupRefusal, makeAndMove, moveAndTell, tellMoved, type GroupChoice } from "./groupMoves";
import { groupNameIssue, type RowGroup } from "./groupPlace";
import { useGroups } from "./useGroups";
import "./groups.css";

export const MOVE_LABEL = MOVE_GROUP_VERB.label;
const TITLE = "Move to group";

export interface MoveToGroupProps {
  target: GroupTarget;
  /** What it is called on the page. */
  title: string;
  /** The group it is in, and who put it there: a terminal's row carries it as it is. */
  now: Pick<RowGroup, "group" | "groupName" | "groupBy" | "groupHarness">;
  /** The project it is listed under without a group; "" when unknown. */
  project: string;
  onClose: () => void;
}

/** The props of it for a terminal's row. */
export function moveRowProps(row: HubRow): Omit<MoveToGroupProps, "onClose"> {
  return { target: { term: row.term.id }, title: row.title, now: row, project: row.project };
}

/** The tool that did it, by its name. */
export const toolName = (harness: string | null | undefined): string => (harness ? agentName(harness) : "An agent");

const byProject = (project: string): string => (project === "" ? "By project" : `By project (${project})`);

function whereNow({ now, project }: MoveToGroupProps): string {
  if (now.group === null || now.groupName === null) return byProject(project).toLowerCase();
  if (now.groupBy === "command") return `${now.groupName}. ${toolName(now.groupHarness)} put it there.`;
  if (now.groupBy === "inherited") return `${now.groupName}, as in the session it goes on from.`;
  return now.groupName;
}

function GroupChoice({ group, current, busy, onPick }: { group: NamedGroup; current: boolean; busy: boolean; onPick: () => void }): ReactElement {
  const agents = group.made_by !== undefined && !group.kept;
  return (
    <button
      type="button"
      className="kb-groupmove__choice"
      data-testid="group-choice"
      data-group={group.id}
      aria-current={current ? "true" : undefined}
      disabled={busy}
      onClick={onPick}
    >
      <Icon.Group aria-hidden="true" />
      <span className="kb-groupmove__name" dir="auto">
        {group.name}
      </span>
      {agents ? <span className="kb-groupmove__by">made by {toolName(group.made_by?.harness)}</span> : null}
      {current ? <Icon.Check aria-hidden="true" /> : null}
    </button>
  );
}

function MoveBody(props: MoveToGroupProps & { leave: (after?: () => void) => void }): ReactElement {
  const { target, now, project, leave } = props;
  const qc = useQueryClient();
  const { open } = useGroups();
  const listed = useSwitchRows();
  const [naming, setNaming] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const newBtn = useRef<HTMLButtonElement | null>(null);
  const from: GroupChoice = now.group === null || now.groupName === null ? null : { id: now.group, name: now.groupName };

  // The row it was opened from goes to another heading, and comes back when the move is refused.
  const refocus = (): void => {
    if (target.term) focusRowMenu(target.term);
  };
  const pick = (to: GroupChoice): void => {
    // Pressing the group it is in already says "yes, here" when somebody else had put it there.
    if (to !== null && to.id === from?.id && now.groupBy === "you") {
      leave();
      return;
    }
    leave(() => {
      void moveAndTell(qc, target, from, to).finally(refocus);
      refocus();
    });
  };
  const make = async (name: string): Promise<void> => {
    if (busy) return;
    setBusy(true);
    setError(null);
    try {
      const to = await makeAndMove(qc, target, name);
      leave(() => {
        tellMoved(qc, target, from, to);
        refocus();
      });
    } catch (e) {
      setError(groupRefusal(e));
      setBusy(false);
    }
  };
  // The page draws no heading for a group with no terminal in it, so this is where such a one is closed.
  const isEmpty = (g: NamedGroup): boolean => listed.every((r) => r.group !== g.id);
  const shut = async (g: NamedGroup): Promise<void> => {
    setBusy(true);
    setError(null);
    try {
      await changeGroup(qc, g.id, { open: false });
    } catch (e) {
      setError(`${g.name} is not closed: ${groupRefusal(e)}`);
    }
    setBusy(false);
    queueMicrotask(() => newBtn.current?.focus());
  };
  const stopNaming = (): void => {
    setNaming(false);
    setError(null);
    queueMicrotask(() => newBtn.current?.focus());
  };

  return (
    <div className="kb-groupmove" data-testid="group-move-body">
      <p className="kb-groupmove__text">
        <bdi>{props.title}</bdi>
      </p>
      <p className="kb-groupmove__text" data-testid="group-move-now">
        Now: <bdi>{whereNow(props)}</bdi>
      </p>
      <div className="kb-groupmove__list" role="group" aria-label="Groups">
        {open.map((g) => (
          <div key={g.id} className="kb-groupmove__line">
            <GroupChoice group={g} current={g.id === from?.id} busy={busy} onPick={() => pick({ id: g.id, name: g.name })} />
            {isEmpty(g) ? (
              <button type="button" className="kb-groupmove__close" data-testid="group-choice-close" aria-label={`Close group ${g.name}`} disabled={busy} onClick={() => void shut(g)}>
                Close group
              </button>
            ) : null}
          </div>
        ))}
        <button
          type="button"
          className="kb-groupmove__choice"
          data-testid="group-choice-project"
          aria-current={from === null ? "true" : undefined}
          disabled={busy}
          onClick={() => pick(null)}
        >
          <Icon.Folder aria-hidden="true" />
          <span className="kb-groupmove__name" dir="auto">
            {byProject(project)}
          </span>
          {from === null ? <Icon.Check aria-hidden="true" /> : null}
        </button>
        {naming ? null : (
          <button ref={newBtn} type="button" className="kb-groupmove__choice" data-testid="group-new" onClick={() => setNaming(true)}>
            <Icon.Plus aria-hidden="true" />
            <span className="kb-groupmove__name">New group…</span>
          </button>
        )}
      </div>
      {naming ? (
        <div className="kb-groupmove__new" data-testid="group-new-form">
          <InlineNameField
            label="Name of the new group"
            placeholder="Name"
            className="kb-groupmove__field"
            confirmLabel="Make and move"
            validate={groupNameIssue}
            onConfirm={(name) => void make(name)}
            onCancel={stopNaming}
          />
        </div>
      ) : null}
      {error !== null ? (
        <p role="alert" className="kb-groupmove__text kb-groupmove__text--err" data-testid="group-move-error">
          {error}
        </p>
      ) : null}
    </div>
  );
}

export interface SmallWindowProps {
  title: string;
  /** The `id` of the phone's sheet. */
  sheetId: string;
  testId: string;
  onClose: () => void;
  /** What stands in it. `leave` closes it, and then runs what it is given. */
  children: (leave: (after?: () => void) => void) => ReactNode;
}

/** The computer's window. */
function SmallDialog({ title, testId, onClose, children }: SmallWindowProps): ReactElement {
  const titleId = useId();
  const dialog = useRef<HTMLDialogElement | null>(null);
  const closeRef = useRef(onClose);
  closeRef.current = onClose;
  useEffect(() => {
    const opener = document.activeElement as HTMLElement | null;
    const el = dialog.current;
    if (el && !el.open) {
      if (typeof el.showModal === "function") el.showModal();
      else el.setAttribute("open", "");
    }
    const onCancel = (e: Event): void => {
      e.preventDefault();
      closeRef.current();
    };
    el?.addEventListener("cancel", onCancel);
    return () => {
      el?.removeEventListener("cancel", onCancel);
      opener?.focus?.();
    };
  }, []);
  const leave = (after?: () => void): void => {
    onClose();
    after?.();
  };
  return (
    <dialog ref={dialog} className="kb-groupmove__dialog" aria-modal="true" aria-labelledby={titleId} data-testid={testId}>
      <header className="kb-groupmove__head">
        <h2 id={titleId}>{title}</h2>
        <button type="button" className="kb-groupmove__close" data-testid={`${testId}-close`} onClick={onClose}>
          Close
        </button>
      </header>
      {children(leave)}
    </dialog>
  );
}

/** One small question over the page: a window on a computer, a sheet on a phone. */
export function SmallWindow(props: SmallWindowProps): ReactElement {
  const phone = usePhonePanel();
  return (
    <FullscreenPortal>
      {phone ? (
        <HubSheet title={props.title} id={props.sheetId} onClose={props.onClose}>
          {({ dismiss }) => props.children(dismiss)}
        </HubSheet>
      ) : (
        <SmallDialog {...props} />
      )}
    </FullscreenPortal>
  );
}

export function MoveToGroup(props: MoveToGroupProps): ReactElement {
  return (
    <SmallWindow title={TITLE} sheetId="kb-group-sheet" testId="group-move" onClose={props.onClose}>
      {(leave) => <MoveBody {...props} leave={leave} />}
    </SmallWindow>
  );
}
