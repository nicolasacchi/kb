// The live half of `paneRoom.ts`: one decision for the page, shared by the left
// column (`hub/HubFrame.tsx`) and the right panel (`TermShell.tsx`).
//
//   * WHEN it is decided: when the window is resized (at most once per animation
//     frame, and once more when its edge has been at rest for ROOM_REST_MS), when
//     this window changes the terminal's text size, when the operator clicks a
//     panel's control, when another terminal is shown, and when the page is mounted. Nothing polls. A text size
//     changed in another tab moves nothing here; the next decision reads it.
//   * In full screen (`pageFullscreen.ts`, or the Conversation view over the
//     window) nothing is decided; leaving it is.
//   * The GRID follows by the side panels' own signal (`announceLayout`), once per
//     decision however many panels moved, or when the page goes from two panes to
//     one or back. A click has announced itself already, and
//     a panel that shrinks during a drag needs no announce: the resize is a cause
//     of its own, and its take goes out when the box is at rest.
//   * The pins live as long as the page: a reload starts from the stored choices.

import { useLayoutEffect, useRef, useSyncExternalStore } from "react";
import { measureCharBox } from "./fitHost";
import { TERM_FONT_FAMILY } from "./fonts";
import { announceLayout } from "./layoutSignal";
import { onPageFullscreen, pageFullscreen } from "./pageFullscreen";
import { COL_SMALL } from "./hub/columnLevels";
import { ROOM_START, chooseColumn, choosePanel, decideRoom, type Chosen, type Room, type RoomInput, type RoomLook, type Side, type SideMode } from "./paneRoom";
import { readChosen } from "./sideChoice";
import { TERM_FONT_EVENT, TERM_FONT_KEY, readTermFont } from "./termFont";

/** The window's edge is at rest when it has not moved for this long (ms): sooner than the grid's own wait, so one take serves both. */
export const ROOM_REST_MS = 200;

const FULL = '[data-kb-cover], [data-kb-reader="full"]';
const TEXT_FIELD = 'textarea, input:not([type="checkbox"], [type="radio"], [type="file"], [type="hidden"])';
/** What xterm's DOM renderer draws in; the WebGL one removes it. */
const DOM_ROWS = ".kb-term__view .xterm-rows";

let room: Room = ROOM_START;
let chosen: Chosen = { left: COL_SMALL, right: "closed" };
let panes = 1;
/** The mounted sides (the desktop layout only). With none, every read starts over from storage. */
let mounts = 0;
let frame: number | null = null;
let fontFrame: number | null = null;
let rest: number | null = null;
/** A mouse button or a finger is down: nothing moves under it. "late": a decision waits for it to go up. */
let press: "none" | "down" | "late" = "none";
/** Set while full screen holds a decision back: ends the watch on the element that covers the window. */
let unwatch: (() => void) | null = null;
/** Ends the watch on the page's full screen. */
let unhear: (() => void) | null = null;
/** The changes of the text size made in this tab since the last frame. */
let fontSteps = 0;
const readers = new Set<() => void>();
/** The mounted sides as their components describe them. */
const sides = new Map<Side, SideHost>();

/** What the rule asks of a side's component. */
interface SideHost {
  /** The side's element on the page now. */
  element: () => Element | null;
  /** Told right before the side shrinks or comes back by itself, with the old content still on the page: the place to see whether it holds the focus. */
  onOwnChange: (shrunk: boolean) => void;
}

/** What the widths depend on, as this window has it now. */
export function roomLook(): RoomLook {
  const font = readTermFont();
  // A canvas reads the glyph the way the terminal does, and costs no layout. Before the face is loaded it would read a stand-in.
  const loaded = "fonts" in document && document.fonts.check(`${font}px "JetBrains Mono"`);
  return {
    font,
    advance: loaded ? (measureCharBox(TERM_FONT_FAMILY, font)?.width ?? null) : null,
    dpr: window.devicePixelRatio || 1,
    // Written on the root element with the preferences (`api/prefs.ts`); reading the inline value costs no style pass.
    // Before a terminal is drawn it is taken to be the usual one.
    renderer: document.querySelector(DOM_ROWS) ? "dom" : "webgl",
    density: parseFloat(document.documentElement.style.getPropertyValue("--density")) || 1,
  };
}

function input(): RoomInput {
  const field = document.activeElement?.matches(TEXT_FIELD) ? document.activeElement : null;
  const typing = (side: Side): boolean => field !== null && sides.get(side)?.element()?.contains(field) === true;
  return { ...roomLook(), width: window.innerWidth, panes, chosen, typing: { left: typing("left"), right: typing("right") } };
}

/** Take `next` as the decision. `by`: the side whose own control was clicked (it looks after itself). */
function apply(next: Room, by?: Side): void {
  if (next === room) return;
  if (by !== "left" && next.left !== room.left) sides.get("left")?.onOwnChange((next.left ?? chosen.left) < (room.left ?? chosen.left));
  if (by !== "right" && next.right !== room.right) sides.get("right")?.onOwnChange(next.right);
  room = next;
  for (const reader of [...readers]) reader();
}

/** Decide for the window as it is now. */
function decide(): void {
  const cover = document.querySelector(FULL);
  if (cover) {
    unwatch?.();
    const seen = new MutationObserver(() => {
      // No edge is moving: the box the terminal gets back is its last one, and its own take waits for no other.
      if (!cover.matches(FULL)) decide();
    });
    seen.observe(cover, { attributes: true, attributeFilter: ["data-kb-cover", "data-kb-reader"] });
    unwatch = () => seen.disconnect();
    return;
  }
  unwatch?.();
  unwatch = null;
  const moving = rest !== null;
  const next = decideRoom(room, input(), moving);
  // Before the page changes: the grid's follow compares with the box of this moment.
  // One pane or two is a change of the box like a side panel's.
  if (!moving && (next.right !== room.right || next.two !== room.two)) announceLayout("right-panel");
  else if (!moving && next.left !== room.left) announceLayout("left-column");
  apply(next);
}

function decideNextFrame(): void {
  frame ??= requestAnimationFrame(() => {
    frame = null;
    decide();
  });
}

function onResize(): void {
  if (rest !== null) window.clearTimeout(rest);
  rest = window.setTimeout(() => {
    rest = null;
    decide();
  }, ROOM_REST_MS);
  decideNextFrame();
}

/** The element that covered may have been replaced meanwhile (another terminal): its own watch then says nothing. */
function onFullscreen(): void {
  if (!pageFullscreen().on) decideNextFrame();
}

function onFont(): void {
  fontSteps += 1;
  fontFrame ??= requestAnimationFrame(() => {
    fontFrame = null;
    const mine = fontSteps > 0;
    fontSteps = 0;
    if (mine) decide();
  });
}

function onPress(): void {
  // A release can get lost (a context menu takes it): the decision that waits for one then waits for the next.
  if (press === "none") press = "down";
}

function onRelease(): void {
  // The next frame: the click of this press has been told by then.
  if (press === "late") decideNextFrame();
  press = "none";
}

function onStorage(e: StorageEvent): void {
  // Another tab's change has just raised the text size event as well (`termFont.ts`): it does not count.
  if (e.key === TERM_FONT_KEY || e.key === null) fontSteps -= 1;
}

function mount(): () => void {
  mounts += 1;
  if (mounts === 1) {
    window.addEventListener("resize", onResize);
    window.addEventListener(TERM_FONT_EVENT, onFont);
    window.addEventListener("storage", onStorage);
    window.addEventListener("pointerdown", onPress, true);
    window.addEventListener("pointerup", onRelease, true);
    window.addEventListener("pointercancel", onRelease, true);
    document.addEventListener("fullscreenchange", onResize);
    unhear = onPageFullscreen(onFullscreen);
  }
  return () => {
    mounts -= 1;
    if (mounts > 0) return;
    window.removeEventListener("resize", onResize);
    window.removeEventListener(TERM_FONT_EVENT, onFont);
    window.removeEventListener("storage", onStorage);
    window.removeEventListener("pointerdown", onPress, true);
    window.removeEventListener("pointerup", onRelease, true);
    window.removeEventListener("pointercancel", onRelease, true);
    document.removeEventListener("fullscreenchange", onResize);
    unhear?.();
    unhear = null;
    if (rest !== null) window.clearTimeout(rest);
    if (frame !== null) cancelAnimationFrame(frame);
    if (fontFrame !== null) cancelAnimationFrame(fontFrame);
    rest = frame = fontFrame = null;
    press = "none";
    fontSteps = 0;
    unwatch?.();
    unwatch = null;
  };
}

function subscribe(reader: () => void): () => void {
  readers.add(reader);
  return () => {
    readers.delete(reader);
  };
}

/** The decision to draw. Before anything is mounted it is made here, so the first paint is right and no panel mounts only to shrink. */
function read(withPanes?: number): Room {
  if (mounts === 0) {
    chosen = readChosen();
    if (withPanes !== undefined) panes = withPanes;
    const next = decideRoom({ ...ROOM_START, pins: room.pins }, input(), false);
    // Two fresh decisions that say the same are one object: a store's snapshot must be stable.
    if (JSON.stringify(next) !== JSON.stringify(room)) room = next;
  }
  return room;
}
const readNone = (): Room => ROOM_START;
const subscribeNone = (): (() => void) => () => undefined;

/** The page around a side, as its component knows it. */
interface SidePage extends SideHost {
  phone: boolean;
  panes?: number;
  termId?: string | null;
}

/**
 * One side takes part in the rule: `mine` is what the operator chose for it. Answers the decision for the page.
 *
 * The frame of the page says the number of terminals side by side (`panes`) and
 * which one is active (`termId`): another one is a new decision, for what covered
 * the window may have gone with the last.
 */
function useRoom<S extends Side>(side: S, mine: Chosen[S], o: SidePage): Room {
  const { phone, panes: count, termId } = o;
  const now = useSyncExternalStore(phone ? subscribeNone : subscribe, phone ? readNone : () => read(count));
  const latest = useRef<SideHost>(o);
  latest.current = o;
  useLayoutEffect(() => {
    if (phone) return;
    const host: SideHost = { element: () => latest.current.element(), onOwnChange: (shrunk) => latest.current.onOwnChange(shrunk) };
    sides.set(side, host);
    const unmount = mount();
    return () => {
      if (sides.get(side) === host) sides.delete(side);
      unmount();
    };
  }, [phone, side]);
  useLayoutEffect(() => {
    const chose = chosen[side] !== mine;
    if (phone || (!chose && (count === undefined || panes === count))) return;
    chosen = { ...chosen, [side]: mine };
    if (count !== undefined) panes = count;
    // A side that gives way to a second pane moves by itself, this one too.
    apply(decideRoom(room, input(), rest !== null), chose ? side : undefined);
  }, [phone, side, mine, count]);
  useLayoutEffect(() => {
    if (phone || termId === undefined) return;
    // A press in the other pane makes it the active one with the button still down.
    if (press === "none") decide();
    else press = "late";
  }, [phone, termId]);
  return now;
}

/** How the right panel is shown: as chosen, or "mini" where it is "open" and the terminal needs the room. On a phone always as chosen. */
export function usePanelRoom(mine: SideMode, o: SidePage): SideMode {
  const now = useRoom("right", mine, o);
  return !o.phone && mine === "open" && now.right ? "mini" : mine;
}

/** The width of the left column to show: the chosen one, or less where the terminal needs the room. */
export function useColumnRoom(mine: number, o: SidePage): number {
  const now = useRoom("left", mine, o);
  return o.phone ? mine : (now.left ?? mine);
}

/**
 * The operator chose for one side with that side's own control: how the right panel is shown, or the column's width.
 * Call it from the action handler; the other side may move with it, in the same commit.
 */
export function chooseSide<S extends Side>(side: S, value: Chosen[S]): void {
  chosen = { ...chosen, [side]: value };
  const at = window.innerWidth;
  const next = side === "left" ? chooseColumn(room, chosen.left, at) : choosePanel(room, chosen.right, at);
  apply(decideRoom(next, input(), rest !== null), side);
}

/** The window can hold two terminals side by side (`holdsPanes`), live: calm at the limit, and unchanged while full screen covers the page. */
export function useHoldsTwo(): boolean {
  return useSyncExternalStore(subscribe, () => read().two);
}

/** Test seam: forget the pins and the last decision. */
export function __resetPaneRoom(): void {
  room = ROOM_START;
  panes = 1;
}
