// BHEAD — the terminal header: ONE calm row for the desktop panel and the
// phone chrome. No fetch and no xterm import: the panel owns the stream's
// values and passes them down. The header additionally reads the shared
// caches (terminal list, live status, browser prefs) through ONE hook,
// `useTermTitle`, for the terminal's automatic name (it leads the desktop bar
// and is the phone bar's title) and its run state (the desktop pill shows the
// same state as the rows, the rail marks and the strip). It reads them only
// where they exist: inside a terminal shell (a terminal id) under a query
// client. And the header is the one place the program's own title is remembered
// (`rememberOscTitle`), which is how the hub, the switcher and the peek card
// come to name a terminal after its current task.
//
// Slots (typed extension points other units fill without editing the panel):
//   `bar`       TERMUI: the verbs the panel offers as icon buttons now (handler and state each); the
//               header places them by `moreVerbs.ts` (group, order, name, icon) and folds the ones that
//               do not fit into More (`barFold.ts`), lowest priority first. In a bar too narrow even
//               for the icons that fold last, the labels and the name give way, then Conversation,
//               the switcher, Full screen and Panels fold too (the switcher and Panels have no menu
//               row of their own and get one while folded); More and Close always stay;
//   `actions`   the host's own controls (the Commands button, the terminal switcher, a binding chip):
//               drawn in the Tools group of the toolbar. The two buttons carry `data-bar-verb`
//               (`commands`, `terminals`): the header folds them by it, out of sight but mounted;
//   `phone`     phone only (`compact`): the title bar's own props (PHUI-TERM: one 45 px bar, four icon
//               buttons; every other verb is a row of the More sheet), see `phone/PhoneTitleBar`;
//   `children`  Close, the last icon of the toolbar;
//   `moreItems` DK-TERM-A: the More `Menu`'s rows (see `moreVerbs.ts` for the order): every verb by
//               name, whatever the bar shows;
//   `find`      DK-TERM-A: the Find UI, rendered inside the bar while it is open. It sits beside the
//               bar's content while its floor (room to type in, whole buttons) fits there; in a bar
//               that cannot hold it, it takes the whole bar until it closes (`data-find="over"`);
//   `readouts`  the grid / font / input / cropped readouts, always in the DOM (hidden), shown by the menu.
// The status chips (`StatusChips`) are the single home of the typed live status.
//
// In full screen the desktop bar is SLIM (`data-slim`): the state, the name and the context on the left, the
// verbs with a `full` place (`moreVerbs.ts`) on the right. The rest is what a narrow bar does anyway: the other
// verbs count as folded from the start, so More has them, wears the mark of one that asks for attention and
// takes the focus of one that goes. The words that are not drawn are in the name's tooltip and description.
// With "Hide bar" on, the slim bar stands outside the window's edge until it is wanted (`barHide.ts`).

import { Fragment, memo, useCallback, useContext, useEffect, useLayoutEffect, useMemo, useRef, useState, type ReactNode, type Ref } from "react";
import { flushSync } from "react-dom";
import { Link } from "react-router-dom";
import { QueryClientContext } from "@tanstack/react-query";
import { Icon } from "@kb/ui/icons";
import { IconBtn } from "@kb/ui/IconBtn";
import { Menu, type MenuItem } from "@kb/ui/Menu";
import { StateMark, type StateMarkState } from "@kb/ui/StateMark";
import { useDocsDoor } from "../lib/projectHere";
import type { StatusChip } from "./statusChips";
import { StatusChips } from "./StatusChips";
import { LISTED, LISTED_WORD, PhoneTitleBar, markFor, stateUnknown, type PhoneTitleBarProps } from "./phone/PhoneTitleBar";
import { useTermRail, type TermRailContextValue } from "./rail/context";
import { showPanelsLabel, useClosedPanelQuestions } from "./rail/registry";
import { RUN_LABEL } from "./hub/runState";
import { rememberOscTitle } from "./hub/termPrefs";
import { noteTermTitle } from "./termEdits";
import { useTermTitle, type TermTitle } from "./useTermTitle";
import { BAR_VERBS, SLIM_AWAY, barGroup, barGroups, barTestId, barVerb, type BarVerb, type BarVerbId, type MoreVerbId } from "./moreVerbs";
import { foldTakes, layBar, type BarLay, type BarRoom, type FoldItem, type TextPiece } from "./barFold";
import { NOT_FOUND, phaseWord } from "./phaseWord";
import { inTerminal } from "./barFocus";
import { PRESUMED_LABEL } from "./BindingChip";
import { BarConversationContext } from "./switcher/barConversation";
import { BAR_HINT_MS, barHint, takeBarHint, useBarPeek, useHideBar } from "./barHide";
import "./termState.css";

export type HeaderPhase = string;

export { StatusChips, NOT_FOUND, phaseWord };

/** One verb of the icon toolbar as the panel offers it now. Its name, icon, group and test id are `moreVerbs.ts`'s. */
export interface BarAct {
  id: MoreVerbId;
  onClick: () => void;
  /** A toggle's state (`aria-pressed`). Absent: a plain action. */
  pressed?: boolean;
  disabled?: boolean;
  /** Why it is disabled: said in the tooltip. */
  reason?: string;
  /** The name when it is not the verb's own (Remove for an ended terminal). */
  label?: string;
  /** What the action does, when the name alone does not say: added to the tooltip. Absent: the verb's own hint, if it has one. */
  hint?: string;
  /** The whole tooltip, when it is not "<name>: <hint>" (a text size says its current value: "Larger text, now 14 px"). */
  tip?: string;
  /** A shortcut, shown in the tooltip. */
  keys?: string;
  /**
   * The action is wanted now (`data-attn`, a dot at the icon's corner): `hint` says why, in the
   * tooltip and as the accessible description, and the icon is never folded into More meanwhile.
   */
  attn?: string;
}

export interface TermHeaderProps {
  harness: string;
  /** The terminal's working directory basename, when known. */
  project?: string;
  phase: HeaderPhase;
  /** Desktop only: the state caption. */
  caption?: string;
  /** Desktop only: why the stream was refused (phase `blocked`). */
  blockedReason?: string | null;
  /** The program's own OSC title, already sanitized (text only). */
  progTitle?: string;
  chips: StatusChip[];
  actions?: ReactNode;
  /**
   * Phone (`compact`) only: everything the title bar needs beyond harness, project, phase and chips
   * (and the automatic name, which the header reads itself).
   */
  phone?: Omit<PhoneTitleBarProps, "harness" | "project" | "name" | "phase" | "chips">;
  /** DK-TERM-A (desktop): the More menu's rows. Without them there is no More button and nothing folds. */
  moreItems?: MenuItem[];
  /** DK-TERM-A (desktop): the Find UI while it is open, drawn inside the bar. */
  find?: ReactNode;
  /** The readouts (input target, grid, font, cropped hint): rendered hidden, the More menu shows them as one line. */
  readouts?: ReactNode;
  /** The live blocked signal: the state mark says "needs you". */
  needsYou?: boolean;
  /** The harness reports it is working: the state mark is the working shape. */
  working?: boolean;
  /** Desktop: the panel is in full screen: the bar is slim. The side panels are not on screen then, so there is no Panels control. */
  fullscreen?: boolean;
  /**
   * TERMUI (desktop): the verbs on offer as icon buttons, in any order. Each is also a row of the More
   * menu (`moreItems`), so folding one out of a narrow bar loses nothing. Without `moreItems` nothing folds.
   */
  bar?: readonly BarAct[];
  compact: boolean;
  children?: ReactNode;
}

const px = (v: string): number => {
  const n = parseFloat(v);
  return Number.isFinite(n) ? n : 0;
};

/** What the sum of the bar's rounded widths may be short by, in px: kept free beside a caption and before the first status chip. */
const ROUNDING_PX = 2;
/** The least a caption is worth showing at, in em: about sixteen letters. */
const CAPTION_LEAST_EM = 8;
/** The least an open Find's input field may be, in em (termState.css: `min-width: 8em`): room to type in. */
const FIND_INPUT_EM = 8;
/**
 * The name's two widths in `ch` (termState.css: `flex-basis: 22ch`, `min-width: 10ch`). The measure
 * reads the basis off the laid-out name and derives the floor from it, so it does not depend on
 * whether the bar has already taken the floor away.
 */
const NAME_KEEP_CH = 22;
const NAME_FLOOR_CH = 10;

/**
 * The least room one item of the bar's text side needs, without the name (`nameRoom`) and an open
 * Find (`findRoom`). Whatever neither shrinks nor grows (the harness word, the state pill) counts
 * whole; everything else (project, program title, chips, the caption's spring) counts at its
 * `min-width` box, which is nothing but its own padding: they only ever get the room that is left
 * (`layBar` hands it out).
 */
function floorOf(el: HTMLElement): number {
  const cs = getComputedStyle(el);
  const margins = px(cs.marginLeft) + px(cs.marginRight);
  // A box cannot be narrower than its own padding and borders, whichever box `min-width` measures.
  const frame = px(cs.paddingLeft) + px(cs.paddingRight) + px(cs.borderLeftWidth) + px(cs.borderRightWidth);
  const least = cs.boxSizing === "border-box" ? Math.max(px(cs.minWidth), frame) : px(cs.minWidth) + frame;
  if (cs.flexShrink === "0" && cs.flexGrow === "0") return margins + el.offsetWidth;
  return margins + least;
}

/** A box's width for the sums below: the laid-out width rounded UP (a sum of rounded-down widths would come out short). */
const wide = (el: Element | null): number => {
  if (el === null) return 0;
  const w = el.getBoundingClientRect().width;
  return w > 0 ? Math.ceil(w) : ((el as HTMLElement).offsetWidth ?? 0);
};

/**
 * The name's room: while icons fold it keeps its 22ch (its `flex-basis`, or its own width when
 * shorter); its floor is the 10ch it may shrink to once they all have; `full` is its whole text,
 * up to the cap of its text box.
 */
function nameRoom(el: HTMLElement): { keep: number; floor: number; full: number } {
  const cs = getComputedStyle(el);
  const margins = px(cs.marginLeft) + px(cs.marginRight);
  const text = el.firstElementChild as HTMLElement | null;
  const own = text?.scrollWidth ?? 0;
  const cap = text ? px(getComputedStyle(text).maxWidth) : 0;
  const basis = px(cs.flexBasis);
  return {
    keep: margins + Math.min(own, basis),
    floor: margins + Math.min(own, (basis * NAME_FLOOR_CH) / NAME_KEEP_CH),
    full: margins + (cap > 0 ? Math.min(own, cap) : own),
  };
}

/**
 * A piece that shows whole or not at all (the project, the program title): its text box says the
 * least it is worth showing at (`min-width`) and how wide the whole text is (up to its `max-width`).
 */
function pieceRoom(el: HTMLElement): TextPiece {
  const text = el.firstElementChild as HTMLElement | null;
  if (text === null) return { min: 0, full: 0 };
  const cs = getComputedStyle(text);
  const cap = px(cs.maxWidth);
  const own = text.scrollWidth;
  const full = cap > 0 ? Math.min(own, cap) : own;
  return { min: Math.min(px(cs.minWidth), full), full };
}

/** The state's caption: its text, measured by the text's own box (the caption itself is the bar's spring). */
function captionRoom(el: HTMLElement, text: Element): TextPiece {
  const full = wide(text) + ROUNDING_PX;
  return { min: Math.min(CAPTION_LEAST_EM * px(getComputedStyle(el).fontSize), full), full };
}

/**
 * An open Find, part by part (so the answer is the same whether it sits in the bar or has taken it
 * over): its input at the least it may be (`min-width`, room to type in), the match note's number,
 * its other parts whole and the gaps between them. `note` is what the note's words add.
 */
function findRoom(box: HTMLElement, gap: number): { floor: number; note: number } {
  const cs = getComputedStyle(box);
  const parts = Array.from(box.children);
  let floor = px(cs.marginLeft) + px(cs.marginRight) + px(cs.columnGap) * Math.max(0, parts.length - 1);
  let note = 0;
  for (const part of parts) {
    // The input's field, at its least. From its font, not its `min-width`: that is given up while Find has the whole bar.
    if (part.tagName === "INPUT" || part.classList.contains("kb-term__findfield")) floor += FIND_INPUT_EM * px(getComputedStyle(part).fontSize);
    else if (part.classList.contains("kb-term__findnote")) {
      floor += wide(part.querySelector(".kb-term__findnote-lead"));
      const rest = part.querySelector<HTMLElement>(".kb-term__findnote-rest");
      // The words are clipped to a dot while the note is short: their own width is their scroll width then.
      note = rest ? Math.max(rest.scrollWidth, wide(rest)) : 0;
    } else floor += wide(part);
  }
  return { floor: floor + gap, note };
}

/** The bar's own flex items beside the toolbar: its text side. The heading is `display: contents`, so its two words count themselves. */
function leadItems(bar: HTMLElement): HTMLElement[] {
  const lead: HTMLElement[] = [];
  for (const el of Array.from(bar.children) as HTMLElement[]) {
    if (el.hidden || el.classList.contains("kb-term__tools")) continue;
    if (el.classList.contains("kb-term__heading")) lead.push(...(Array.from(el.children) as HTMLElement[]));
    else lead.push(el);
  }
  return lead;
}

const outer = (el: HTMLElement | null): number => {
  if (el === null) return 0;
  const cs = getComputedStyle(el);
  return el.offsetWidth + px(cs.marginLeft) + px(cs.marginRight);
};

/** The bar's natural widths: everything `layBar` needs but the width of the bar itself. */
interface BarWidths {
  items: FoldItem[];
  room: BarRoom;
  /** The room a rule between two groups takes. */
  rule: number;
}

/**
 * The natural widths of what the bar holds, read off the laid-out bar in ONE batch; null for a bar
 * that is not laid out. Every icon button wears the same class, so one
 * button (More, which never folds) gives the width of the ones that are folded away; the host's
 * actions slot is read piece by piece (its Commands button, its switcher, its label chip). Nothing
 * that is read depends on what is folded or given up now: a folded switcher and a label that is gone
 * are taken out of the flow but keep their boxes (termState.css), a rule's width is the toolbar's
 * gap, and the name's floor comes from its basis; a chip, a project or a program title that got no
 * room, and everything an open Find has taken the bar from, likewise keep their boxes. Only a chip
 * in the row can be squeezed by it, so the chips are read with all of them out of it (`data-chips`
 * 0, the one write, before the first read): the caller writes the bar's own count back. So the
 * widths do not depend on the bar's width, and one measure serves every width.
 * `held` are the icons that ask for attention now: they stay in the bar while the first tier folds.
 * `slim`: only the verbs of the slim bar are counted, each with its place there.
 */
function measureBar(bar: HTMLElement, offered: ReadonlySet<string>, held: ReadonlySet<string>, slim: boolean): BarWidths | null {
  if (bar.querySelector(".kb-term__chips") !== null) bar.setAttribute("data-chips", "0");
  const tools = bar.querySelector<HTMLElement>(".kb-term__tools");
  const unit = tools?.querySelector<HTMLElement>('[data-group="tail"] .kb-term__vbtn')?.offsetWidth ?? 0;
  if (tools === null || unit === 0) return null;
  const gap = px(getComputedStyle(bar).columnGap);
  const slot = tools.querySelector<HTMLElement>(".kb-term__actions");
  const text: BarRoom = { fixed: 0, chip: slim ? 0 : outer(slot?.querySelector<HTMLElement>(".kb-term-binding") ?? null), labels: 0, name: 0, nameFloor: 0 };
  for (const el of leadItems(bar)) {
    if (el.classList.contains("kb-term__name")) {
      const room = nameRoom(el);
      text.name = room.keep;
      text.nameFloor = room.floor;
      text.nameFull = room.full;
      // The name stays an item of the bar down to nothing: its gap is never given back.
      text.fixed += gap;
      continue;
    }
    if (el.classList.contains("kb-term__find")) {
      text.find = findRoom(el, gap);
      continue;
    }
    if (el.classList.contains("kb-term__harness") || el.classList.contains("kb-term__project")) text.labels += floorOf(el) + gap;
    else text.fixed += floorOf(el) + gap;
    if (el.classList.contains("kb-term__project")) text.project = pieceRoom(el);
    else if (el.classList.contains("kb-term__progtitle")) text.title = pieceRoom(el);
    else if (el.classList.contains("kb-term__caption") && el.firstElementChild !== null) text.caption = captionRoom(el, el.firstElementChild);
    else if (el.classList.contains("kb-term__chips")) {
      const between = px(getComputedStyle(el).columnGap);
      // The first chip carries the reserve: the widths read here are whole px, and a few that were
      // rounded down would let a last chip in that the layout then has half a px too little for.
      text.chips = Array.from(el.children).map((chip, i) => wide(chip) + (i > 0 ? between : ROUNDING_PX));
    }
  }
  const rule = px(getComputedStyle(tools).columnGap);
  const switcher = slot?.querySelector<HTMLElement>('[data-bar-verb="terminals"]') ?? null;
  const items: FoldItem[] = [];
  for (const v of BAR_VERBS) {
    const place = slim ? v.bar.full : v.bar;
    if (place === undefined) continue;
    let width = unit;
    if (v.id === "commands") {
      if (!slot?.querySelector('[data-bar-verb="commands"]')) continue;
    } else if (v.id === "terminals") {
      if (switcher === null) continue;
      width = switcher.offsetWidth;
    } else if (!offered.has(v.id)) continue;
    // The one button with a word beside its icon; it never folds in the slim bar, so it can be read there.
    else if (slim && v.bar.on?.word !== undefined) width = wide(tools.querySelector(`[data-bar-verb="${v.id}"]`)) || unit;
    items.push({ id: v.id, group: v.bar.group, width, keep: place.keep, unit: v.bar.unit, hold: held.has(v.id), last: place.last });
  }
  return { items, room: text, rule };
}

/**
 * The boxes of the bar that keep their size at every width of it: one of them changing means the
 * widths themselves changed (a web font arrived, a text or control size was set), not the window.
 */
const FIXED_BOXES = '.kb-term__harness, .kb-term__state, [data-group="tail"] .kb-term__vbtn';

/**
 * Whether a change of the tree at `node` can change what the bar's items take. Not the hidden
 * readouts or the open list of terminals, and not the header's own icons (they come and go with the fold); the
 * host's slot can.
 */
function takesRoom(node: Node): boolean {
  const el = node instanceof Element ? node : node.parentElement;
  if (el === null || el.closest(".kb-term__readouts, .kb-term-switcher__pop") !== null) return false;
  return el.closest(".kb-term__tools") === null || el.closest(".kb-term__actions") !== null;
}

/**
 * Everything of a layout but the fold: attributes the stylesheet acts on, on elements that stay
 * mounted. They are written to the bar directly, so a width that folds nothing renders nothing;
 * React draws `data-fold` with the icons it belongs to and never names these.
 */
function writeLay(bar: HTMLElement, lay: BarLay): void {
  const attrs: Record<string, string | null> = {
    "data-squeeze": lay.squeeze.length > 0 ? lay.squeeze.join(" ") : null,
    "data-chips": lay.chips === null ? null : String(lay.chips),
    "data-drop": lay.drop.length > 0 ? lay.drop.join(" ") : null,
    "data-find": lay.find,
    "data-note": lay.find !== null && lay.note === "short" ? "short" : null,
  };
  for (const [name, value] of Object.entries(attrs)) {
    if (bar.getAttribute(name) === value) continue;
    if (value === null) bar.removeAttribute(name);
    else bar.setAttribute(name, value);
  }
}

/**
 * The word of a run state; null for an idle mark on a phase that is not live (connecting,
 * reconnecting, blocked, ...): that is a state of the connection, and its word is `phaseWord`'s.
 */
export function stateWord(phase: HeaderPhase, mark: StateMarkState): string | null {
  if (mark === "pinned") return null;
  if (mark === "idle" && phase !== "live" && phase !== LISTED) return null;
  return RUN_LABEL[mark];
}

/**
 * What a caption adds to the pill beside it: "in 3s" after "reconnecting", "not permitted" after
 * "blocked". Empty when the pill has said it all.
 */
function captionRest(caption: string, phase: HeaderPhase, word: string): string {
  if (caption === phase || caption === word) return "";
  // "signed out, reload" beside the "signed out" pill adds "reload".
  const said = [`${phase}: `, `${phase} `, `${word}, `].find((p) => caption.startsWith(p));
  const rest = said === undefined ? caption : caption.slice(said.length);
  return word === "not found" && rest === NOT_FOUND ? "" : rest;
}

/** The state as a tinted pill: the mark plus its word. The word is the name, so the mark is not announced twice. */
const StateDot = memo(function StateDot({ phase, mark, word }: { phase: HeaderPhase; mark: StateMarkState; word: string }) {
  return (
    <span
      className={`kb-term__state kb-term__state--${phase} kb-term__state--pill`}
      data-testid="kb-term-state"
      data-phase={phase}
      data-mark={mark}
      title={phase === LISTED ? LISTED_WORD : phase}
    >
      <span className="kb-term__state-mark" aria-hidden="true">
        <StateMark state={mark} />
      </span>
      <span className="kb-term__state-word">{word}</span>
    </span>
  );
});

const BarChips = memo(StatusChips);

/** The phases of a connection that is gone. One that is made again counts only after the terminal was live (`DeskBar`). */
const LOST: ReadonlySet<HeaderPhase> = new Set(["reconnecting", "expired", "blocked"]);

/**
 * What stands at the window's top edge while the bar is hidden: the strip that brings it, a small notice of what
 * the bar would say when the agent waits or the connection is lost, and, for a moment, the hint. The strip takes
 * the pointer's events, so a program under it that uses the mouse does not get them; the other two take none.
 */
function HiddenBar({ edge, says, hint }: { edge: Ref<HTMLDivElement>; says: { mark: StateMarkState; word: string; kind: "needs" | "lost" } | null; hint: string }) {
  const [hinting, setHinting] = useState(false);
  useEffect(() => {
    if (takeBarHint()) setHinting(true);
  }, []);
  useEffect(() => {
    if (!hinting) return;
    const timer = window.setTimeout(() => setHinting(false), BAR_HINT_MS);
    return () => window.clearTimeout(timer);
  }, [hinting]);
  return (
    <>
      <div className="kb-term__edge" data-testid="kb-term-bar-edge" aria-hidden="true" ref={edge} onMouseDown={keepFocus} />
      <div className="kb-term__overbar" data-testid="kb-term-bar-over">
        {says ? (
          // The pill it repeats is still in the tree, and the panel's own live region has said it.
          <span className="kb-term__barnotice" data-testid="kb-term-bar-notice" data-kind={says.kind} aria-hidden="true">
            <StateMark state={says.mark} />
            {says.word}
          </span>
        ) : null}
        <span role="status" className="kb-term__barhint-slot">
          {hinting ? (
            <span className="kb-term__barhint" data-testid="kb-term-bar-hint">
              {hint}
            </span>
          ) : null}
        </span>
      </div>
    </>
  );
}

const LEAD_GLYPHS_RE = /^[^\p{L}\p{N}]+/u;
const bareTitle = (s: string): string => s.replace(/\s+/g, " ").replace(LEAD_GLYPHS_RE, "").trim();

/**
 * True when the program title says what the automatic name already says: equal once the leading
 * status glyphs are gone, case-insensitively, or the name is that title cut short (a name is capped
 * and then ends in an ellipsis).
 */
export function sameTitle(name: string, progTitle: string): boolean {
  const a = bareTitle(name).toLowerCase();
  const b = bareTitle(progTitle).toLowerCase();
  if (a === b) return true;
  if (!a.endsWith("…")) return false;
  const stem = a.slice(0, -1).trimEnd();
  return stem !== "" && b.startsWith(stem);
}

type DeskBarProps = Omit<TermHeaderProps, "compact" | "phone">;

/** No measure (no menu to fold into, or nothing laid out): everything shows and the stylesheet alone decides. */
const NOTHING_GIVEN: BarLay = { fold: [], squeeze: [], chips: null, drop: [], find: null, note: "full" };

/** The folded switcher's trigger, still mounted (and out of sight): the Terminals row presses it. */
const SWITCHER_TRIGGER = '.kb-term__actions [data-bar-verb="terminals"]';

/** The menu rows of the icons that have none of their own, for the ones that are folded now. */
function foldRows(
  folded: readonly string[],
  toggle: { open: boolean; toggle: () => void } | null,
  bar: { current: HTMLElement | null },
  questions: number,
): MenuItem[] {
  const rows: MenuItem[] = [];
  if (folded.includes("terminals")) {
    const v = barVerb("terminals");
    const G = Icon[v.icon];
    rows.push({
      id: "bar-terminals",
      label: v.label,
      icon: <G aria-hidden="true" />,
      onSelect: () => bar.current?.querySelector<HTMLElement>(SWITCHER_TRIGGER)?.click(),
      attrs: { "data-testid": "kb-term-more-terminals" },
    });
  }
  if (folded.includes("panels") && toggle) {
    const G = Icon[barVerb("panels").icon];
    rows.push({
      id: "bar-panels",
      label: toggle.open ? "Hide panels" : showPanelsLabel(questions),
      icon: <G aria-hidden="true" />,
      onSelect: toggle.toggle,
      attrs: { "data-testid": "kb-term-more-panels" },
    });
  }
  return rows;
}

/** `rows` go where the verbs end: before the menu's first rule (at the end of a menu without one). */
function withFoldRows(items: readonly MenuItem[], rows: readonly MenuItem[]): MenuItem[] {
  if (rows.length === 0) return items as MenuItem[];
  const at = items.findIndex((it) => "rule" in it);
  const cut = at === -1 ? items.length : at;
  return [...items.slice(0, cut), ...rows, ...items.slice(cut)];
}

interface BarButtonProps extends Omit<BarAct, "id" | "onClick"> {
  verb: BarVerb;
  /** Runs the verb's action as it is at the click. The same function for good, so a new handler alone renders no button. */
  onPress: (id: BarVerbId) => void;
}

/** On mousedown: the press does not take the keyboard from where it is (Tab still reaches the button). */
const keepFocus = (e: { preventDefault(): void }): void => e.preventDefault();

/** One verb of the toolbar as an icon button: its name, its tooltip, its pressed and disabled states. */
const BarButton = memo(function BarButton({ verb, onPress, pressed, disabled, reason, label: own, hint, tip, keys, attn: asks }: BarButtonProps) {
  const on = pressed === true ? verb.bar.on : undefined;
  const label = own ?? on?.label ?? verb.label;
  const Glyph = Icon[on?.icon ?? verb.icon];
  // The tooltip says why a disabled button is disabled, else what the action does when its name does not.
  const note = disabled === true ? reason : (hint ?? verb.bar.hint);
  // Attention is for an action that can be taken: a disabled button asks for none.
  const attn = disabled === true ? undefined : asks;
  return (
    <IconBtn
      label={label}
      icon={<Glyph aria-hidden="true" />}
      testId={barTestId(verb)}
      size="sm"
      {...(on?.word ? { word: on.word } : {})}
      className={`kb-term__vbtn${verb.tone === "danger" ? " kb-term__vbtn--danger" : ""}`}
      attrs={{
        "data-bar-verb": verb.id,
        ...(attn ? { "data-attn": attn } : {}),
        ...(attn && note ? { "aria-description": note.charAt(0).toUpperCase() + note.slice(1) } : {}),
      }}
      disabled={disabled === true}
      // A toggle that wears another name while it is on says its state with that.
      {...(pressed === undefined || verb.bar.on !== undefined ? {} : { "aria-pressed": pressed })}
      {...(tip ? { titleText: tip } : note ? { titleText: `${label}: ${note}` } : {})}
      {...(keys ? { keys } : {})}
      onMouseDown={keepFocus}
      onClick={() => onPress(verb.id)}
    />
  );
});

/** The toggle of the side panels, from the shell's context. */
const PanelsButton = memo(function PanelsButton({ toggle, questions }: { toggle: NonNullable<TermRailContextValue["railToggle"]>; questions: number }) {
  return (
    <IconBtn
      label={toggle.open ? "Hide panels" : showPanelsLabel(questions)}
      badge={!toggle.open && questions > 0 ? questions : undefined}
      icon={<Icon.Panel aria-hidden="true" />}
      testId="term-rail-toggle"
      size="sm"
      className="kb-term__vbtn"
      attrs={{ "data-bar-verb": "panels" }}
      aria-expanded={toggle.open}
      aria-controls={toggle.controlsId}
      onMouseDown={keepFocus}
      onClick={toggle.toggle}
    />
  );
});

/** More. `attn` is the mark of an icon that asked for attention and had to fold: More asks in its place, and says for `what`. */
const MoreMenu = memo(function MoreMenu({ items, attn, what }: { items: MenuItem[]; attn?: string; what: string }) {
  return (
    <Menu
      className="kb-term__menu"
      align="end"
      returnFocus="origin"
      trigger={{
        label: "More",
        icon: <Icon.More aria-hidden="true" />,
        testId: "kb-term-more",
        size: "sm",
        className: "kb-term__vbtn",
        ...(attn === undefined ? {} : { titleText: `More (${what})`, attrs: { "data-attn": attn, "aria-description": what } }),
      }}
      items={items}
    />
  );
});

/** The desktop title bar. `named` is the terminal's shared row reading, null when there is none. */
function DeskBar({ named, ...props }: DeskBarProps & { named: TermTitle | null }) {
  const { harness, project, phase, caption, progTitle, chips, actions, moreItems, find, readouts, bar, children } = props;
  const rail = useTermRail();
  // The project's word in the bar is also the way to its documents.
  const docs = useDocsDoor("terminal", rail.termId);
  // In full screen the panels are not on screen: there is no control for what cannot be seen.
  const toggle = props.fullscreen === true ? undefined : rail.railToggle;
  // While the panels are closed; an open one, or its strip, has the number itself.
  const questions = useClosedPanelQuestions();
  const name = named !== null && named.source !== "fallback" ? named.title : null;
  let dup = false;
  let fullName = name;
  if (name !== null && progTitle && sameTitle(name, progTitle)) {
    dup = true;
    // A capped name hides the longer program title it was cut from: the tooltip keeps the whole of it.
    if (name.endsWith("…")) fullName = bareTitle(progTitle);
  }
  const shownTitle = progTitle && !dup ? progTitle : "";
  // Slim only where More holds what is not drawn.
  const slim = props.fullscreen === true && !!moreItems;
  const barChips = useMemo(() => (slim ? chips.filter((c) => c.id === "context") : chips), [slim, chips]);

  // What is on offer now, by id: the panel's verbs plus the icons the header draws itself. The actions
  // slot (Commands, the switcher) is the host's: the measure finds what it holds in the DOM.
  const acts = new Map<BarVerbId, BarAct>((bar ?? []).map((a) => [a.id, a]));
  const actsNow = useRef(acts);
  actsNow.current = acts;
  const press = useCallback((id: BarVerbId): void => actsNow.current.get(id)?.onClick(), []);
  const offered = new Set<string>(acts.keys());
  if (toggle) offered.add("panels");
  if (moreItems) offered.add("more");
  if (children) offered.add("close");
  const offerKey = [...offered].sort().join(" ");
  // An icon that asks for attention stays in the bar: the fold is measured again when one starts or stops asking.
  const held = new Set((bar ?? []).filter((a) => a.attn !== undefined && a.disabled !== true).map((a) => a.id as string));
  const heldKey = [...held].sort().join(" ");
  // The slim bar's rows of More, as if they had folded: the ones on offer.
  const away = slim ? SLIM_AWAY.filter((id) => (id === "commands" ? !!actions : offered.has(id))) : NOTHING_GIVEN.fold;

  // Icons fold only where the menu can still reach them. The natural widths are measured before the
  // first paint and again when what takes room changes; a resize in between reads the bar's own width
  // and does arithmetic. Only the fold is state (icons mount and unmount with it, and the menu names
  // the folded ones): the rest of the layout is attributes (`writeLay`).
  const barRef = useRef<HTMLDivElement | null>(null);
  const canFold = !!moreItems;
  const findOpen = !!find;
  const [folded, setFolded] = useState<readonly string[]>(NOTHING_GIVEN.fold);
  /** The layout the bar has now, and the bar's width it was made for. */
  const given = useRef<BarLay>(NOTHING_GIVEN);
  const givenAt = useRef(-1);
  /** Null: something that takes room changed, so the next layout measures first. */
  const widths = useRef<BarWidths | null>(null);
  const content = useRef<MutationObserver | null>(null);
  // Who takes the keyboard focus once the new layout is in the page, so it never falls to the page:
  //   more       the icon that has it folds, and More holds that verb now;
  //   findInput  an open Find takes the whole bar, and the control that has it goes out of sight;
  //   find       a Find that had the whole bar has closed: back to where Find is opened from, its
  //              icon when that is in the bar and More when it is folded.
  const focusTo = useRef<"more" | "findInput" | "find" | null>(null);
  const giveFocus = (): void => {
    const to = focusTo.current;
    focusTo.current = null;
    if (to === null) return;
    const at = (sel: string): HTMLElement | null => barRef.current?.querySelector<HTMLElement>(sel) ?? null;
    const target =
      to === "findInput"
        ? at(".kb-term__find input")
        : ((to === "find" ? at('[data-testid="kb-term-find-toggle"]') : null) ?? at('[data-testid="kb-term-more"]'));
    target?.focus();
  };
  const layOut = useRef<(inCommit: boolean) => void>(() => {});
  layOut.current = (inCommit) => {
    const el = barRef.current;
    if (el === null) return;
    let width = widths.current === null ? 0 : el.clientWidth;
    if (widths.current !== null && width === givenAt.current) return;
    // 0: the widths are to be measured first (before any read, so a measure costs one layout), or
    // the bar has no width, and whether it is laid out at all only a measure can tell.
    if (width === 0) {
      // Every change of the tree so far is in this measure: none of them asks for another.
      content.current?.takeRecords();
      widths.current = canFold ? measureBar(el, offered, held, slim) : null;
      width = el.clientWidth;
    }
    const w = widths.current;
    const prev = given.current;
    const laid = w === null ? NOTHING_GIVEN : layBar(w.items, w.room, width, w.rule);
    const next = slim ? { ...laid, fold: [...away, ...laid.fold] } : laid;
    given.current = next;
    givenAt.current = width;
    // Read before the layout is applied, while the icon is still there. Focus outside the bar and
    // in the Find box is never touched.
    const active = document.activeElement;
    const inBar = active !== null && el.contains(active) ? active : null;
    const icon = inBar !== null && inBar.closest(".kb-term__tools") !== null ? inBar.closest("[data-bar-verb]") : null;
    // Not when the close already gave the keyboard back to the terminal.
    if (prev.find === "over" && !findOpen) focusTo.current = inTerminal(active) ? null : "find";
    else if (next.find === "over" && prev.find !== "over" && inBar !== null && inBar.closest(".kb-term__find") === null) focusTo.current = "findInput";
    else focusTo.current = foldTakes(prev.fold, next.fold, icon?.getAttribute("data-bar-verb") ?? null) ? "more" : null;
    writeLay(el, next);
    // The fold is committed before this frame is painted: React flushes a layout effect's update
    // with its commit, but an observer's it would schedule for later, and the bar would be painted
    // with icons that do not fit.
    if (next.fold.join(" ") === prev.fold.join(" ")) giveFocus();
    else if (inCommit) setFolded(next.fold);
    else flushSync(() => setFolded(next.fold));
  };
  useLayoutEffect(giveFocus, [folded]);
  useLayoutEffect(() => {
    widths.current = null;
    layOut.current(true);
  }, [canFold, slim, offerKey, heldKey, name, findOpen]);
  useEffect(() => {
    const el = barRef.current;
    if (!canFold || !el) return;
    const remeasure = (): void => {
      widths.current = null;
      layOut.current(false);
    };
    // What the bar holds: a chip, the project, a match note, the host's own label. Told before the
    // frame is laid out, whatever box it ends up changing.
    const changes = new MutationObserver((records) => {
      if (records.some((r) => takesRoom(r.target))) remeasure();
    });
    changes.observe(el, { childList: true, characterData: true, subtree: true });
    content.current = changes;
    // How wide the same content is. A font only some names need changes none of the fixed boxes.
    document.fonts?.addEventListener("loadingdone", remeasure);
    const sizes: ResizeObserver[] = [];
    if (typeof ResizeObserver !== "undefined") {
      const fixed = new ResizeObserver(remeasure);
      for (const box of Array.from(el.querySelectorAll(FIXED_BOXES))) fixed.observe(box, { box: "border-box" });
      // The bar's own width: at most one callback per frame, and nothing a layout does changes it.
      const own = new ResizeObserver(() => layOut.current(false));
      own.observe(el);
      sizes.push(fixed, own);
    }
    return () => {
      changes.disconnect();
      content.current = null;
      document.fonts?.removeEventListener("loadingdone", remeasure);
      for (const ro of sizes) ro.disconnect();
    };
    // `slim` moves More to another group: the boxes to watch are looked up again.
  }, [canFold, slim]);

  const mark = markFor(phase, props.needsYou === true, props.working === true, named?.run ?? null);
  const word = stateWord(phase, mark) ?? phaseWord(phase, props.blockedReason);
  const captionText = caption ? captionRest(caption, phase, word) : "";
  const unknown = stateUnknown(phase, props.needsYou === true, props.working === true, named?.run ?? null);

  // What the slim bar does not draw, in words: the name's tooltip and its accessible description.
  const unsaid = slim
    ? [
        ...(name !== null ? [harness] : []),
        ...(project ? [`folder ${project}`] : []),
        ...(shownTitle ? [`title ${shownTitle}`] : []),
        ...chips.filter((c) => c.id !== "context").map((c) => c.label),
        ...(captionText ? [captionText] : []),
        ...(rail.presumed === true ? [PRESUMED_LABEL.toLowerCase()] : []),
      ]
    : [];
  const headTitle = [name !== null ? fullName : slim ? harness : null, ...unsaid].filter((x): x is string => !!x).join(" \u00b7 ");
  const headSays = unsaid.length > 0 ? { "aria-description": unsaid.join(", ") } : {};

  const hiding = useHideBar() && slim;
  const edgeRef = useRef<HTMLDivElement | null>(null);
  const peeks = useBarPeek(barRef, edgeRef, hiding, findOpen);
  const wasLive = useRef(false);
  if (phase === "live") wasLive.current = true;
  const lost = LOST.has(phase) || (phase === "connecting" && wasLive.current);
  const kind = mark === "needs" ? "needs" : lost ? "lost" : null;

  // An icon held for attention that the narrowest bar folded all the same: its mark moves to More.
  const lostAct = (bar ?? []).find((a) => a.attn !== undefined && a.disabled !== true && folded.includes(a.id));
  const lostWhat = lostAct ? `${lostAct.label ?? barVerb(lostAct.id).label}${lostAct.hint ? `: ${lostAct.hint}` : ""}` : "";
  // The two icons that have no menu row of their own get one while they are folded, after the verbs
  // (before the menu's first rule): the switcher's opens the same list, Panels' is the same toggle.
  const menuItems = useMemo(
    () => (moreItems ? withFoldRows(moreItems, foldRows(folded, toggle ?? null, barRef, questions)) : undefined),
    [moreItems, folded, toggle, questions],
  );

  const cell = (v: BarVerb): ReactNode => {
    switch (v.id) {
      case "commands":
        // The host's slot sits where Commands does; the Commands button in it folds by CSS (it must stay
        // mounted: it owns the palette and its shortcut, and the menu's Commands row clicks it).
        return actions ? (
          <div className="kb-term__actions" data-testid="kb-term-actions" key="actions">
            {/* The list of terminals offers the same action. */}
            <BarConversationContext.Provider value={acts.get("conversation") ?? null}>{actions}</BarConversationContext.Provider>
          </div>
        ) : null;
      case "terminals":
        return null;
      case "panels":
        return toggle && !folded.includes(v.id) ? <PanelsButton key={v.id} toggle={toggle} questions={questions} /> : null;
      case "more":
        return menuItems ? <MoreMenu key={v.id} items={menuItems} attn={lostAct?.attn} what={lostWhat} /> : null;
      case "close":
        return children && !folded.includes(v.id) ? <Fragment key={v.id}>{children}</Fragment> : null;
      default: {
        const act = acts.get(v.id);
        return act && !folded.includes(v.id) ? (
          <BarButton
            key={v.id}
            verb={v}
            onPress={press}
            pressed={act.pressed}
            disabled={act.disabled}
            reason={act.reason}
            label={act.label}
            hint={act.hint}
            tip={act.tip}
            keys={act.keys}
            attn={act.attn}
          />
        ) : null;
      }
    }
  };

  const drawn = (
    <div
      className="kb-term__bar"
      data-testid="kb-term-bar"
      data-slim={slim ? "" : undefined}
      data-hide={hiding ? (peeks ? "shown" : "away") : undefined}
      data-fold={folded.length > 0 ? folded.join(" ") : undefined}
      ref={barRef}
    >
      {name !== null ? (
        // The outer box is what the bar sizes (termState.css); the text box inside ellipsizes. `dir="auto"`:
        // a right-to-left name is cut at its end, not at its beginning. The name is the page's heading.
        <span className="kb-term__name" data-testid="kb-term-name" title={headTitle} {...headSays} dir="auto" role="heading" aria-level={1}>
          <span className="kb-term__name-text">{name}</span>
        </span>
      ) : null}
      {slim && name !== null ? null : (
        <span className={`kb-term__heading${name !== null ? " kb-term__heading--sub" : ""}`}>
          {/* A terminal with no name yet is headed by its harness. */}
          <span
            className="kb-term__harness"
            data-testid="kb-term-harness"
            {...(name === null ? { role: "heading", "aria-level": 1 } : {})}
            {...(slim ? { title: headTitle, ...headSays } : {})}
          >
            {harness}
          </span>
          {project && !slim ? (
            <span className="kb-term__project" data-testid="kb-term-project">
              <span className="kb-term__project-text">
                {docs ? (
                  <Link to={docs.to} title={`${docs.text}. ${docs.title}`} data-testid="kb-term-project-docs">
                    {project}
                  </Link>
                ) : (
                  project
                )}
              </span>
            </span>
          ) : null}
        </span>
      )}
      {unknown ? null : <StateDot phase={phase} mark={mark} word={word} />}
      {shownTitle && !slim ? (
        // The outer box is what the bar squeezes; the inner text drops out of it (termState.css)
        // once the box is too narrow to say anything.
        <span className="kb-term__progtitle" data-testid="kb-term-title" title={shownTitle} dir="auto">
          <span className="kb-term__progtitle-text">{shownTitle}</span>
        </span>
      ) : null}
      <BarChips chips={barChips} />
      {captionText && !slim ? (
        // The outer box is the bar's spring; the text in it is what the bar gives room to.
        <span className="kb-term__caption" data-testid="kb-term-caption" title={captionText}>
          <span className="kb-term__caption-text">{captionText}</span>
        </span>
      ) : (
        <span className="kb-term__caption" aria-hidden="true" />
      )}
      {find}
      <div className="kb-term__tools" role="group" aria-label="Terminal actions" data-testid="kb-term-tools">
        {barGroups(slim).map((g) => {
          const cells = barGroup(g.id).map(cell);
          return cells.some((c) => c !== null) ? (
            <span className="kb-term__tgroup" role="group" aria-label={g.label} data-group={g.id} key={g.id}>
              {cells}
            </span>
          ) : null;
        })}
      </div>
      {readouts ? (
        <span className="kb-term__readouts" data-testid="kb-term-readouts" hidden>
          {readouts}
        </span>
      ) : null}
    </div>
  );
  return (
    <>
      {drawn}
      {hiding ? (
        <HiddenBar edge={edgeRef} says={kind !== null && !peeks ? { mark, word, kind } : null} hint={barHint(acts.get("fullscreen")?.keys)} />
      ) : null}
    </>
  );
}

/** The bar for the layout: the phone title bar (`compact`) or the desktop bar, each given the row reading. */
function Bar({ named, compact, phone, ...bar }: TermHeaderProps & { named: TermTitle | null }) {
  if (!compact) return <DeskBar {...bar} named={named} />;
  if (!phone) return null;
  // The automatic name takes the project's place on the phone (the project is in the hub).
  const name = named !== null && named.source !== "fallback" ? named.title : undefined;
  return <PhoneTitleBar harness={bar.harness} project={bar.project} name={name} run={named?.run ?? null} phase={bar.phase} chips={bar.chips} {...phone} />;
}

/** The bar with the terminal's shared row reading: the only place the hook is called. */
function NamedBar({ termId, ...props }: TermHeaderProps & { termId: string }) {
  return <Bar {...props} named={useTermTitle(termId)} />;
}

export function TermHeader(props: TermHeaderProps) {
  const { termId, sid, presumed } = useTermRail();
  const { progTitle } = props;
  // The shared caches exist only for a terminal in a shell (it has an id) under a query client. A
  // header mounted without either (a bare panel, an isolated phone view) renders from its props.
  const client = useContext(QueryClientContext);
  const shared = client !== undefined && termId !== "";
  // The ONE place the program's own title is remembered (desktop and phone): the hub, the switcher
  // and the peek card pick it up through the prefs event. A spinner frame is not a change there.
  // The title is stamped with the terminal's VERIFIED session, so it cannot outlive that session and
  // keep naming the terminal after an old task; a binding that is only the server's folder guess
  // vouches for nothing and passes null.
  //
  // A title that has NOT changed is stamped again only when its session goes from unknown to
  // verified (the program titled itself before the first beat bound it). It is never carried from
  // one verified session to another: after a re-bind the old title is still on the screen until the
  // program sets a new one, and saving it under the new session would name that session after the
  // old task on every surface. A title that does change is saved under the session it changed in.
  const stamped = useRef<{ termId: string; title: string; sid: string | null } | null>(null);
  useEffect(() => {
    if (!termId || !progTitle) return;
    const verified = presumed === true ? null : (sid ?? null);
    const last = stamped.current;
    const same = last !== null && last.termId === termId && last.title === progTitle;
    if (same && !(last.sid === null && verified !== null)) return;
    rememberOscTitle(termId, progTitle, presumed === true ? null : sid);
    // A runner that reports titles names the terminal from the list row: that row learns it now too.
    if (client !== undefined) noteTermTitle(client, termId, progTitle, verified);
    stamped.current = { termId, title: progTitle, sid: verified };
  }, [client, termId, progTitle, sid, presumed]);

  return shared ? <NamedBar termId={termId} {...props} /> : <Bar named={null} {...props} />;
}
