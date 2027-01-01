// Moving a whole project or a named group in a list of terminals: drag its heading with the mouse, or Ctrl+Shift+Up /
// Down on the focused heading. On the Terminals page its menu has Move up and Move down too, and on a phone only that
// moves one. The left column (at its large size, where the headings are) and the Terminals page share this. How a row
// is moved is `useRowOrder.ts`; the two never take each other's drag or key.
//
// Nothing slides: the block is where it was, then where it went.

import { createContext, useContext, useLayoutEffect, useRef, type DragEvent, type KeyboardEvent, type PointerEvent, type RefObject } from "react";
import { QueryClientContext } from "@tanstack/react-query";
import { toast } from "../../lib/toast";
import { groupRefusal } from "../groups/groupMoves";
import type { HubRow } from "../hub/termHub";
import { blocksStandStill, movableBlocks, stepBlock, stepBlockTo, type BlockStep } from "./blockOrder";
import { sendBlockMove } from "./orderMoves";
import { say } from "./say";
import type { RowOrderHandlers } from "./useRowOrder";
import "./order.css";

/** What a list says of the place of its blocks. Null where they cannot be moved. */
export interface BlockOrder {
  /** There is another block it can change places with. */
  movable: (key: string) => boolean;
  canMove: (key: string, dir: 1 | -1) => boolean;
  /** From a menu: the focus is given back to the button of that menu. */
  move: (key: string, dir: 1 | -1) => void;
  /** The operator moved one, so there is a way back. */
  standsStill: boolean;
  /** Without an order of the operator's this list puts who needs him first, and not all by name. */
  needsFirst: boolean;
}
export const BlockOrderContext = createContext<BlockOrder | null>(null);

const DRAG_TYPE = "application/x-kb-terminals";
/** Inside the element that is the whole block: the heading that has the focus, and the line that is taken hold of. */
const HEAD = "[data-block-head]";
const GRIP = "[data-block-grip]";
const BLOCK = "[data-block]";
const MENU = '[data-testid="order-menu"], [data-testid="group-menu"]';

const elementOf = (t: EventTarget | null): Element | null => (t instanceof Element ? t : null);
const keyOf = (el: Element | null): string | undefined => el?.closest<HTMLElement>(BLOCK)?.dataset.block;

/**
 * `ref`: what holds the blocks. `all`: every row there is. `shown`: the blocks as they are drawn. `whole`: every
 * block, in the order this list has without a filter; asked for only when one is moved.
 */
export function useBlockOrder(
  ref: RefObject<HTMLElement | null>,
  all: readonly HubRow[],
  shown: readonly { key: string; name: string }[],
  whole: () => readonly string[],
  needsFirst = false,
): { order: BlockOrder; onKey: (e: KeyboardEvent<HTMLElement>) => boolean; handlers: RowOrderHandlers } {
  // Without the page's store there is no list to put in order.
  const qc = useContext(QueryClientContext);
  const can = movableBlocks(all);
  const keys = shown.map((b) => b.key).filter((k) => can.has(k));
  const drawn = shown.map((b) => b.key).join("\n");
  const latest = useRef(drawn);
  latest.current = drawn;
  const full = (): string[] => whole().filter((k) => can.has(k));

  /** A block that was moved, until the list shows it in its new place: what gets the focus back when it lost it. */
  const moved = useRef<{ key: string; was: string; menu: boolean } | null>(null);
  useLayoutEffect(() => {
    const m = moved.current;
    if (m === null || m.was === drawn) return;
    moved.current = null;
    const block = [...(ref.current?.querySelectorAll<HTMLElement>(BLOCK) ?? [])].find((el) => el.dataset.block === m.key);
    const head = block?.querySelector<HTMLElement>(HEAD);
    const active = document.activeElement;
    // Put elsewhere in the page, an element can lose the focus. One that went on to something else keeps it there.
    if (active === null || active === document.body) (m.menu ? block?.querySelector<HTMLElement>(MENU) : head)?.focus({ preventScroll: true });
    if (block?.contains(document.activeElement)) head?.scrollIntoView?.({ block: "nearest" });
  });

  const nameOf = (key: string): string => shown.find((b) => b.key === key)?.name ?? "The project";
  const go = (key: string, step: BlockStep | null, by: "keys" | "menu" | "mouse"): void => {
    if (step === null || qc === undefined) return;
    const name = nameOf(key);
    if (by !== "mouse") moved.current = { key, was: drawn, menu: by === "menu" };
    sendBlockMove(qc, step.ask).then(
      () => say(`${name} moved. It is number ${step.place} of ${step.of}.`),
      (e: unknown) => {
        // It goes back to where it was, and can lose the focus once more.
        moved.current = by === "mouse" ? null : { key, was: latest.current, menu: by === "menu" };
        toast.err(`Not moved: ${groupRefusal(e)}`);
      },
    );
  };

  const order: BlockOrder = {
    movable: (key) => keys.length > 1 && keys.includes(key),
    canMove: (key, dir) => stepBlock(keys, keys, key, dir) !== null,
    move: (key, dir) => go(key, stepBlock(keys, full(), key, dir), "menu"),
    standsStill: blocksStandStill(all),
    needsFirst,
  };

  /** True when the key was this hook's. */
  const onKey = (e: KeyboardEvent<HTMLElement>): boolean => {
    if (!(e.ctrlKey || e.metaKey) || !e.shiftKey || e.altKey) return false;
    if (e.key !== "ArrowUp" && e.key !== "ArrowDown") return false;
    const head = elementOf(e.target);
    const key = head?.matches(HEAD) ? keyOf(head) : undefined;
    if (key === undefined) return false;
    e.preventDefault();
    const dir = e.key === "ArrowUp" ? -1 : 1;
    const step = stepBlock(keys, full(), key, dir);
    // At the end nothing moves, so who does not see the list is told.
    if (step === null && order.movable(key) && !order.canMove(key, dir)) say(`${nameOf(key)} is the ${dir === -1 ? "first" : "last"} one already.`);
    go(key, step, "keys");
    return true;
  };

  const touch = useRef(false);
  const dragged = useRef<string | null>(null);
  /** Where it would land; kept while the pointer is between two blocks. */
  const spot = useRef<{ el: HTMLElement; side: "before" | "after"; over: string } | null>(null);
  const mark = (next: typeof spot.current, moves = false): void => {
    if (spot.current?.el !== next?.el) delete spot.current?.el.dataset.orderDrop;
    spot.current = next;
    if (next === null) return;
    if (moves) next.el.dataset.orderDrop = next.side;
    else delete next.el.dataset.orderDrop;
  };
  const end = (): void => {
    dragged.current = null;
    mark(null);
  };

  const handlers: RowOrderHandlers = {
    onPointerDownCapture: (e: PointerEvent<HTMLElement>) => {
      touch.current = e.pointerType === "touch";
    },
    onDragStart: (e: DragEvent<HTMLElement>) => {
      // The one before may have ended unheard: what was dragged went from the page.
      end();
      const grip = elementOf(e.target);
      const key = grip?.matches(GRIP) ? keyOf(grip) : undefined;
      if (key === undefined) return;
      // A long press while the list is scrolled takes hold of nothing.
      if (touch.current || !order.movable(key)) {
        e.preventDefault();
        return;
      }
      dragged.current = key;
      e.dataTransfer.setData(DRAG_TYPE, key);
    },
    onDragOver: (e: DragEvent<HTMLElement>) => {
      const key = dragged.current;
      if (key === null) return;
      const el = elementOf(e.target)?.closest<HTMLElement>(BLOCK) ?? null;
      const over = el?.dataset.block;
      if (el !== null && over !== undefined && keys.includes(over)) {
        const { top, height } = el.getBoundingClientRect();
        const side = e.clientY < top + height / 2 ? "before" : "after";
        mark({ el, side, over }, stepBlockTo(keys, keys, key, over, side) !== null);
      }
      if (spot.current === null) return;
      e.preventDefault();
      e.dataTransfer.dropEffect = "move";
    },
    onDragLeave: (e: DragEvent<HTMLElement>) => {
      if (!e.currentTarget.contains(elementOf(e.relatedTarget))) mark(null);
    },
    onDrop: (e: DragEvent<HTMLElement>) => {
      const key = dragged.current;
      const at = spot.current;
      end();
      if (key === null || at === null) return;
      e.preventDefault();
      go(key, stepBlockTo(keys, full(), key, at.over, at.side), "mouse");
    },
    onDragEnd: end,
  };
  return { order, onKey, handlers };
}

/** The handlers of the rows and of the blocks on one element. */
export function bothOrders(a: RowOrderHandlers, b: RowOrderHandlers): RowOrderHandlers {
  return {
    onPointerDownCapture: (e) => {
      a.onPointerDownCapture(e);
      b.onPointerDownCapture(e);
    },
    onDragStart: (e) => {
      a.onDragStart(e);
      b.onDragStart(e);
    },
    onDragOver: (e) => {
      a.onDragOver(e);
      b.onDragOver(e);
    },
    onDragLeave: (e) => {
      a.onDragLeave(e);
      b.onDragLeave(e);
    },
    onDrop: (e) => {
      a.onDrop(e);
      b.onDrop(e);
    },
    onDragEnd: () => {
      a.onDragEnd();
      b.onDragEnd();
    },
  };
}
