// The menu of a named group's heading: a new session in it, its name, and closing it. An agent's group also says who
// made it, and can be kept. The whole group can be moved up and down among the projects. One whose terminals the operator put in order has the way back to the automatic order.

import { useContext, type ReactElement } from "react";
import { useQueryClient } from "@tanstack/react-query";
import { Icon } from "@kb/ui/icons";
import { Menu, type MenuItem } from "@kb/ui/Menu";
import { killTerm } from "../../api/terms";
import { useConfirmOptional } from "../../components/ConfirmProvider";
import { timeAgo } from "../../lib/time";
import { toast } from "../../lib/toast";
import { isEndedRow } from "../hub/hubActions";
import { usePhoneEntries } from "../hub/PutOnPhone";
import type { HubRow } from "../hub/termHub";
import { useSwitchRows } from "../hub/useSwitchRows";
import { automaticOrder, blockEntries } from "../order/OrderMenu";
import { BlockOrderContext } from "../order/useBlockOrder";
import { endedKind } from "../pause/pauseModel";
import { changeGroup, groupRefusal, refreshGroups } from "./groupMoves";
import { GroupBusyError } from "./groupsApi";
import { toolName } from "./MoveToGroup";
import { useGroups } from "./useGroups";

/**
 * Over for good: what closing the group clears away. A paused one waits, and so does one the machine's restart took
 * while it can come back; one that does not answer may run.
 */
function isOver(row: HubRow): boolean {
  const { term } = row;
  const kind = endedKind(term);
  const waits = kind === "paused" || (kind === "restarted" && term.ended?.resume.available === true);
  return isEndedRow(row) && !term.stale && !waits;
}

export function GroupMenu({
  id,
  now,
  phone,
  onNew,
  onRename,
}: {
  id: string;
  phone: boolean;
  /** Epoch milliseconds. */
  now: number;
  onNew: (group: string) => void;
  onRename: () => void;
}): ReactElement | null {
  const qc = useQueryClient();
  const confirm = useConfirmOptional();
  const all = useSwitchRows();
  const blocks = useContext(BlockOrderContext);
  const onPhone = usePhoneEntries({ group: id }, phone);
  const group = useGroups(false).open.find((g) => g.id === id);
  if (group === undefined) return null;
  const { name, made_by: made } = group;

  const close = async (): Promise<void> => {
    const rows = all.filter((r) => r.group === id);
    const over = rows.filter(isOver);
    const busy = rows.length - over.length;
    if (busy > 0) {
      toast.err(`${name} is not closed: ${new GroupBusyError(busy).message}`);
      return;
    }
    if (over.length > 0) {
      const ok =
        confirm !== null &&
        (await confirm({
          title: `Close ${name}?`,
          body: `${over.length === 1 ? "1 ended terminal is" : `${over.length} ended terminals are`} removed from this list. Saved conversations stay in Worklog.`,
          confirmLabel: "Close group",
        }));
      if (!ok) return;
    }
    let ended: readonly string[];
    try {
      ({ ended = [] } = await changeGroup(qc, id, { open: false }));
    } catch (e) {
      toast.err(`${name} is not closed: ${groupRefusal(e)}`);
      return;
    }
    // Only what was asked about, and what the daemon says is over too.
    const gone = over.filter((r) => ended.includes(r.term.id));
    const done = await Promise.allSettled(gone.map((r) => killTerm(r.term.id)));
    if (gone.length > 0) refreshGroups(qc);
    const left = done.filter((d) => d.status === "rejected").length;
    if (left > 0) toast.err(`${name} is closed, but ${left} of its ended terminals could not be removed.`);
    else toast.ok(`${name} is closed.`);
  };

  const keep = (): void => {
    changeGroup(qc, id, { keep: true }).then(
      () => toast.ok(`${name} is kept.`),
      (e: unknown) => toast.err(`Not kept: ${groupRefusal(e)}`),
    );
  };

  const items: MenuItem[] = [
    ...(made === undefined ? [] : [{ heading: `Made by ${toolName(made.harness)}, ${timeAgo(group.created_unix, now)}` }]),
    { id: "new", label: "New session here", icon: <Icon.Plus aria-hidden="true" />, onSelect: () => onNew(id), attrs: { "data-testid": "group-menu-new" } },
    { id: "rename", label: "Rename", icon: <Icon.Pen aria-hidden="true" />, onSelect: onRename, attrs: { "data-testid": "group-menu-rename" } },
    ...(made !== undefined && !group.kept
      ? [{ id: "keep", label: "Keep", icon: <Icon.Check aria-hidden="true" />, onSelect: keep, attrs: { "data-testid": "group-menu-keep" } }]
      : []),
    ...onPhone,
    ...blockEntries(qc, blocks, `group:${id}`),
    ...automaticOrder(qc, all.filter((r) => r.group === id && !r.groupAlone)),
    { id: "close", label: "Close group", icon: <Icon.X aria-hidden="true" />, onSelect: () => void close(), attrs: { "data-testid": "group-menu-close" } },
  ];
  return (
    <Menu
      align="end"
      items={items}
      surfaceLabel={`Group ${name}`}
      trigger={(ctx) => (
        <button
          ref={ctx.ref}
          id={ctx.triggerId}
          type="button"
          className="kb-hubact__btn"
          data-testid="group-menu"
          aria-label={`Actions for the group ${name}`}
          title="Group actions"
          {...ctx.aria}
          onClick={ctx.toggle}
        >
          <Icon.More aria-hidden="true" />
        </button>
      )}
    />
  );
}
