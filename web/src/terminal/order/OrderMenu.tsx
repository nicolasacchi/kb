// The quiet menu at the head of a list of terminals: the way back from an order of one's own, there only while that
// list stands still. On the Terminals page it moves the whole project too (`BlockOrderContext`).

import { useContext, useLayoutEffect, useRef, type ReactElement } from "react";
import { useQueryClient, type QueryClient } from "@tanstack/react-query";
import { Icon } from "@kb/ui/icons";
import { Menu, type MenuEntry } from "@kb/ui/Menu";
import { toast } from "../../lib/toast";
import { groupRefusal } from "../groups/groupMoves";
import type { HubRow } from "../hub/termHub";
import { blocksByName, orderAgain } from "./orderMoves";
import { isFixed } from "./ownOrder";
import { BlockOrderContext, type BlockOrder } from "./useBlockOrder";
import "../hub/hubActions.css";
import "./order.css";

export const AUTOMATIC_ORDER = "Use the automatic order";

/** The menu entry, or nothing while no row of these stands still. */
export function automaticOrder(qc: QueryClient, rows: readonly HubRow[]): MenuEntry[] {
  if (!rows.some(isFixed)) return [];
  const onSelect = (): void => {
    orderAgain(qc, rows).then(
      () => toast.ok("The list has the automatic order again."),
      (e: unknown) => toast.err(`Not changed: ${groupRefusal(e)}`),
    );
  };
  return [{ id: "automatic", label: AUTOMATIC_ORDER, icon: <Icon.Refresh aria-hidden="true" />, onSelect, attrs: { "data-testid": "order-automatic" } }];
}

export const BY_NAME = "Back to order by name";

function byName(qc: QueryClient, hint?: string): MenuEntry {
  const onSelect = (): void => {
    blocksByName(qc).then(
      () => toast.ok("The projects are not in your order any more."),
      (e: unknown) => toast.err(`Not changed: ${groupRefusal(e)}`),
    );
  };
  return { id: "by-name", label: BY_NAME, icon: <Icon.Refresh aria-hidden="true" />, onSelect, ...(hint === undefined ? {} : { hint }), attrs: { "data-testid": "order-by-name" } };
}

/** What the menu of a heading can do with its block. `block`: its key. */
export function blockEntries(qc: QueryClient, order: BlockOrder | null, block: string): MenuEntry[] {
  if (order === null) return [];
  const step = (dir: 1 | -1, id: string, label: string, icon: ReactElement): MenuEntry => ({
    id,
    label,
    icon,
    disabled: !order.canMove(block, dir),
    onSelect: () => order.move(block, dir),
    attrs: { "data-testid": id },
  });
  return [
    ...(order.movable(block)
      ? [step(-1, "block-up", "Move up", <Icon.ArrowUp aria-hidden="true" />), step(1, "block-down", "Move down", <Icon.ArrowDown aria-hidden="true" />)]
      : []),
    // By name is not the whole truth on a page that puts first who needs him.
    ...(order.standsStill ? [byName(qc, order.needsFirst ? "For all projects. Here those that need you come first." : undefined)] : []),
  ];
}

/** At the head of the column, while the projects stand in an order of the operator's. */
export function ByNameMenu(): ReactElement {
  const qc = useQueryClient();
  return <HeadMenu items={[byName(qc)]} name="Order of the projects" small testid="order-blocks" />;
}

interface OrderMenuProps {
  rows: readonly HubRow[];
  /** What the list is called on the page. */
  title: string;
  /** On a line of small text. */
  small?: boolean;
  /** The key of the block it is the heading of, where that can be moved from here. */
  block?: string;
}

export function OrderMenu({ rows, title, small = false, block }: OrderMenuProps): ReactElement | null {
  const order = useContext(BlockOrderContext);
  const own = block !== undefined && order !== null && (order.movable(block) || order.standsStill);
  return own || rows.some(isFixed) ? <OrderButton rows={rows} title={title} small={small} order={own ? order : null} block={block ?? ""} /> : null;
}

function OrderButton({ rows, title, small, order, block }: { rows: readonly HubRow[]; title: string; small: boolean; order: BlockOrder | null; block: string }): ReactElement {
  const qc = useQueryClient();
  return <HeadMenu items={[...blockEntries(qc, order, block), ...automaticOrder(qc, rows)]} name={`Order of ${title}`} small={small} testid="order-menu" />;
}

function HeadMenu({ items, name, small, testid }: { items: MenuEntry[]; name: string; small: boolean; testid: string }): ReactElement {
  const root = useRef<HTMLSpanElement | null>(null);
  useLayoutEffect(() => {
    const el = root.current;
    const section = el?.closest("section, nav");
    // It goes away with the order: the first row of its list gets the focus it had.
    return () => {
      if (el?.contains(document.activeElement)) section?.querySelector<HTMLElement>("a[data-term]")?.focus();
    };
  }, []);
  return (
    <span ref={root} className={`kb-order__menu${small ? " kb-order__menu--small" : ""}`}>
      <Menu
        fixed
        align="end"
        items={items}
        surfaceLabel={name}
        trigger={(ctx) => (
          <button
            ref={ctx.ref}
            id={ctx.triggerId}
            type="button"
            className="kb-hubact__btn"
            data-testid={testid}
            aria-label={name}
            title="Order"
            {...ctx.aria}
            onClick={ctx.toggle}
          >
            <Icon.More aria-hidden="true" />
          </button>
        )}
      />
    </span>
  );
}
