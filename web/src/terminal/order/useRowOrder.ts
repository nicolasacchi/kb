// Moving a row in a list of terminals: drag it with the mouse, or Ctrl+Shift+Up / Down on the focused row. The
// left column and the Terminals page share this. A row moves inside the list it is in. A finger never
// drags one: on a phone the row's menu has Move up and Move down (`RowOrderContext`).
//
// Nothing slides: the row is where it was, then where it went.

import {
  createContext,
  useCallback,
  useContext,
  useLayoutEffect,
  useMemo,
  useRef,
  type DragEvent,
  type KeyboardEvent,
  type PointerEvent,
  type RefObject,
} from "react";
import { QueryClientContext } from "@tanstack/react-query";
import { toast } from "../../lib/toast";
import { groupRefusal } from "../groups/groupMoves";
import type { HubRow } from "../hub/termHub";
import { sendMove } from "./orderMoves";
import { stepBy, stepNextTo, stepToTop, type OrderStep } from "./ownOrder";
import { say } from "./say";
import "./order.css";

/** For `aria-keyshortcuts` on a row that can be moved. */
export const ORDER_KEYS = "Control+Shift+ArrowUp Control+Shift+ArrowDown";

/** What the menu of a row can do with it. Null outside a list that can be put in order. */
export interface RowOrder {
  canMove: (id: string, dir: 1 | -1) => boolean;
  move: (id: string, dir: 1 | -1) => void;
  toTop: (id: string) => void;
}
export const RowOrderContext = createContext<RowOrder | null>(null);

const DRAG_TYPE = "application/x-kb-terminal";
const ROW = "a[data-term]";

const elementOf = (t: EventTarget | null): Element | null => (t instanceof Element ? t : null);

export interface RowOrderHandlers {
  onPointerDownCapture: (e: PointerEvent<HTMLElement>) => void;
  onDragStart: (e: DragEvent<HTMLElement>) => void;
  onDragOver: (e: DragEvent<HTMLElement>) => void;
  onDragLeave: (e: DragEvent<HTMLElement>) => void;
  onDrop: (e: DragEvent<HTMLElement>) => void;
  onDragEnd: () => void;
}

/**
 * `ref`: what holds the lists. `all`: every row of the page. `lists`: the rows as they are drawn, one array for each
 * list. `box`: the selector of what a row is drawn in. `order` keeps its identity while the rows do.
 */
export function useRowOrder(
  ref: RefObject<HTMLElement | null>,
  all: readonly HubRow[],
  lists: readonly (readonly HubRow[])[],
  box: string,
): { order: RowOrder; onKey: (e: KeyboardEvent<HTMLElement>) => boolean; handlers: RowOrderHandlers } {
  // Without the page's store there is no list to put in order.
  const qc = useContext(QueryClientContext);
  const drawn = useRef({ all, lists });
  drawn.current = { all, lists };
  const listOf = (id: string): readonly HubRow[] => drawn.current.lists.find((l) => l.some((r) => r.term.id === id)) ?? [];

  /** A row moved with the keyboard, until the list shows it in its new place. */
  const moved = useRef<{ id: string; was: string } | null>(null);
  const shown = (): string => drawn.current.lists.flatMap((l) => l.map((r) => r.term.id)).join(" ");
  useLayoutEffect(() => {
    const m = moved.current;
    if (m === null || m.was === shown()) return;
    moved.current = null;
    const row = [...(ref.current?.querySelectorAll<HTMLElement>(ROW) ?? [])].find((el) => el.dataset.term === m.id);
    const active = document.activeElement;
    // Put elsewhere in the page, an element can lose the focus. One that went on to something else keeps it there.
    if (active === null || active === document.body) row?.focus();
    if (row !== undefined && row === document.activeElement) row.scrollIntoView?.({ block: "nearest" });
  });

  const go = useCallback(
    (id: string, step: OrderStep | null, keyboard: boolean): void => {
      if (step === null || qc === undefined) return;
      const title = drawn.current.all.find((r) => r.term.id === id)?.title ?? "The terminal";
      if (keyboard) moved.current = { id, was: shown() };
      sendMove(qc, step.ask).then(
        () => say(`${title} moved. It is number ${step.place} of ${step.of}.`),
        (e: unknown) => {
          moved.current = null;
          toast.err(`Not moved: ${groupRefusal(e)}`);
        },
      );
    },
    [qc],
  );

  const order = useMemo<RowOrder>(() => {
    const list = (id: string): readonly HubRow[] => lists.find((l) => l.some((r) => r.term.id === id)) ?? [];
    return {
      canMove: (id, dir) => stepBy(list(id), all, id, dir) !== null,
      move: (id, dir) => go(id, stepBy(list(id), all, id, dir), false),
      toTop: (id) => go(id, stepToTop(list(id), all, id), false),
    };
    // The arrays of `lists` are what the caller memoises, not the array around them.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [all, go, ...lists]);

  /** True when the key was this hook's. */
  const onKey = (e: KeyboardEvent<HTMLElement>): boolean => {
    if (!(e.ctrlKey || e.metaKey) || !e.shiftKey || e.altKey) return false;
    if (e.key !== "ArrowUp" && e.key !== "ArrowDown") return false;
    const id = elementOf(e.target)?.matches(ROW) ? (e.target as HTMLElement).dataset.term : undefined;
    if (id === undefined) return false;
    e.preventDefault();
    const dir = e.key === "ArrowUp" ? -1 : 1;
    go(id, stepBy(listOf(id), drawn.current.all, id, dir), true);
    return true;
  };

  const touch = useRef(false);
  const dragged = useRef<string | null>(null);
  const marked = useRef<HTMLElement | null>(null);
  const mark = (el: HTMLElement | null, side?: "before" | "after"): void => {
    if (marked.current !== el) delete marked.current?.dataset.orderDrop;
    marked.current = el;
    if (el !== null) el.dataset.orderDrop = side;
  };
  const end = (): void => {
    dragged.current = null;
    mark(null);
  };
  /** Where a drop would put the dragged row: null over anything but another row of its list. */
  const spot = (e: DragEvent<HTMLElement>): { el: HTMLElement; side: "before" | "after"; step: OrderStep | null } | null => {
    const id = dragged.current;
    const el = elementOf(e.target)?.closest<HTMLElement>(box);
    if (id === null || !el) return null;
    const over = (el.matches(ROW) ? el : el.querySelector<HTMLElement>(ROW))?.dataset.term;
    const list = listOf(id);
    if (over === undefined || !list.some((r) => r.term.id === over)) return null;
    const { top, height } = el.getBoundingClientRect();
    const side = e.clientY < top + height / 2 ? "before" : "after";
    return { el, side, step: stepNextTo(list, drawn.current.all, id, over, side) };
  };

  const handlers: RowOrderHandlers = {
    onPointerDownCapture: (e) => {
      touch.current = e.pointerType === "touch";
    },
    onDragStart: (e) => {
      // The one before may have ended unheard: what was dragged went from the page.
      end();
      const id = elementOf(e.target)?.closest<HTMLElement>(ROW)?.dataset.term;
      if (id === undefined) return;
      // A long press while the list is scrolled takes hold of nothing.
      if (touch.current) {
        e.preventDefault();
        return;
      }
      if (stepBy(listOf(id), drawn.current.all, id, 1) === null && stepBy(listOf(id), drawn.current.all, id, -1) === null) return;
      dragged.current = id;
      e.dataTransfer.setData(DRAG_TYPE, id);
    },
    onDragOver: (e) => {
      const at = spot(e);
      if (at === null) {
        mark(null);
        return;
      }
      e.preventDefault();
      e.dataTransfer.dropEffect = "move";
      mark(at.step === null ? null : at.el, at.side);
    },
    onDragLeave: (e) => {
      if (!e.currentTarget.contains(elementOf(e.relatedTarget))) mark(null);
    },
    onDrop: (e) => {
      const at = spot(e);
      const id = dragged.current;
      end();
      if (at === null || id === null) return;
      // The row is a link: without this the browser may open it.
      e.preventDefault();
      go(id, at.step, false);
    },
    onDragEnd: end,
  };
  return { order, onKey, handlers };
}
