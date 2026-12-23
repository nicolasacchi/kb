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

import { Fragment, useContext, useEffect, useLayoutEffect, useRef, useState, type ReactNode } from "react";
import { QueryClientContext } from "@tanstack/react-query";
import { Icon } from "@kb/ui/icons";
import { IconBtn } from "@kb/ui/IconBtn";
import { Menu, type MenuItem } from "@kb/ui/Menu";
import { StateMark, type StateMarkState } from "@kb/ui/StateMark";
import type { StatusChip } from "./statusChips";
import { StatusChips } from "./StatusChips";
import { PhoneTitleBar, markFor, type PhoneTitleBarProps } from "./phone/PhoneTitleBar";
import { useTermRail } from "./rail/context";
import { RUN_LABEL, type RunState } from "./hub/runState";
import { rememberOscTitle } from "./hub/termPrefs";
import { useTermTitle, type TermTitle } from "./useTermTitle";
import { BAR_GROUPS, BAR_VERBS, barGroup, barTestId, barVerb, type BarVerb, type MoreVerbId } from "./moreVerbs";
import { foldTakes, layBar, sameLay, type BarLay, type BarRoom, type FoldItem, type TextPiece } from "./barFold";
import "./termState.css";

export type HeaderPhase = string;

export { StatusChips };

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
  /** Desktop: the panel is in full screen. The side panels are not on screen then, so there is no Panels control. */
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

/** What the sum of the bar's rounded widths may be short by, in px: kept free before the first status chip is let in. */
const ROUNDING_PX = 2;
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

/**
 * What folds, what the text gives up and who gets the room that is left, read off the laid-out bar:
 * ONE batch of layout reads and no writes, then the pure model (`layBar`). Every icon button wears the same class, so one
 * button (More, which never folds) gives the width of the ones that are folded away; the host's
 * actions slot is read piece by piece (its Commands button, its switcher, its label chip). Nothing
 * that is read depends on what is folded or given up now: a folded switcher and a label that is gone
 * are taken out of the flow but keep their boxes (termState.css), a rule's width is the toolbar's
 * gap, and the name's floor comes from its basis; a chip, a project or a program title that got no
 * room, and everything an open Find has taken the bar from, likewise keep their boxes. So the same
 * bar always gives the same answer.
 * `held` are the icons that ask for attention now: they stay in the bar while the first tier folds.
 */
export function measureBar(bar: HTMLElement, offered: ReadonlySet<string>, held: ReadonlySet<string> = NONE_HELD): BarLay {
  const tools = bar.querySelector<HTMLElement>(".kb-term__tools");
  const unit = tools?.querySelector<HTMLElement>('[data-group="tail"] .kb-term__vbtn')?.offsetWidth ?? 0;
  if (tools === null || unit === 0) return NOTHING_GIVEN;
  const gap = px(getComputedStyle(bar).columnGap);
  const slot = tools.querySelector<HTMLElement>(".kb-term__actions");
  const text: BarRoom = { fixed: 0, chip: outer(slot?.querySelector<HTMLElement>(".kb-term-binding") ?? null), labels: 0, name: 0, nameFloor: 0 };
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
    let width = unit;
    if (v.id === "commands") {
      if (!slot?.querySelector('[data-bar-verb="commands"]')) continue;
    } else if (v.id === "terminals") {
      if (switcher === null) continue;
      width = switcher.offsetWidth;
    } else if (!offered.has(v.id)) continue;
    items.push({ id: v.id, group: v.bar.group, width, keep: v.bar.keep, unit: v.bar.unit, hold: held.has(v.id), last: v.bar.last });
  }
  return layBar(items, text, bar.clientWidth, rule);
}

/**
 * The word a state wears in the bar. Every run state has one; an idle mark on a phase that is not
 * live (connecting, reconnecting, ...) is a connection phase, not a run state, and stays a bare mark
 * (its caption says what is going on).
 */
export function stateWord(phase: HeaderPhase, mark: StateMarkState): string | null {
  if (mark === "pinned") return null;
  if (mark === "idle" && phase !== "live") return null;
  return RUN_LABEL[mark];
}

/** The state as a tinted pill: the mark plus its word. The word is the name, so the mark is not announced twice. */
function StateDot({ phase, mark }: { phase: HeaderPhase; mark: StateMarkState }) {
  const word = stateWord(phase, mark);
  return (
    <span
      className={`kb-term__state kb-term__state--${phase}${word ? " kb-term__state--pill" : ""}`}
      data-testid="kb-term-state"
      data-phase={phase}
      data-mark={mark}
      title={phase}
    >
      {word ? (
        <>
          <span className="kb-term__state-mark" aria-hidden="true">
            <StateMark state={mark} />
          </span>
          <span className="kb-term__state-word">{word}</span>
        </>
      ) : (
        <StateMark state={mark} />
      )}
    </span>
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

/**
 * The ONE state the pill shows. Ended and the connection phases are the stream's own (`phase`), and
 * the panel's blocked signal is the freshest there is, so it wins. On a live terminal everything else
 * is the shared row's run state (`run`): the same reading the rows, the rail marks and the strip
 * show, which also knows a stalled turn, a terminal no session has reported in for, and a term row
 * that says working while no live-status row names it. `working` only speaks when there is no row.
 * A row that already says "ended" under a live stream is the list running ahead: the stream decides.
 */
export function barMark(phase: HeaderPhase, needsYou: boolean, working: boolean, run: RunState | null): StateMarkState {
  const own = markFor(phase === "blocked" ? "live" : phase, needsYou || phase === "blocked", working);
  if (phase !== "live" || own === "needs") return own;
  return run !== null && run !== "ended" ? run : own;
}

type DeskBarProps = Omit<TermHeaderProps, "compact" | "phone">;

/** No measure (no menu to fold into, or nothing laid out): everything shows and the stylesheet alone decides. */
const NOTHING_GIVEN: BarLay = { fold: [], squeeze: [], chips: null, drop: [], find: null, note: "full" };
const NONE_HELD: ReadonlySet<string> = new Set();

/** The folded switcher's trigger, still mounted (and out of sight): the Terminals row presses it. */
const SWITCHER_TRIGGER = '.kb-term__actions [data-bar-verb="terminals"]';

/** The menu rows of the icons that have none of their own, for the ones that are folded now. */
function foldRows(
  folded: readonly string[],
  toggle: { open: boolean; toggle: () => void } | null,
  bar: { current: HTMLElement | null },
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
      label: toggle.open ? "Hide panels" : "Show panels",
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

/** One verb of the toolbar as an icon button: its name, its tooltip, its pressed and disabled states. */
function BarButton({ verb, act }: { verb: BarVerb; act: BarAct }) {
  const on = act.pressed === true ? verb.bar.on : undefined;
  const label = act.label ?? on?.label ?? verb.label;
  const Glyph = Icon[on?.icon ?? verb.icon];
  // The tooltip says why a disabled button is disabled, else what the action does when its name does not.
  const note = act.disabled === true ? act.reason : (act.hint ?? verb.bar.hint);
  // Attention is for an action that can be taken: a disabled button asks for none.
  const attn = act.disabled === true ? undefined : act.attn;
  return (
    <IconBtn
      label={label}
      icon={<Glyph aria-hidden="true" />}
      testId={barTestId(verb)}
      size="sm"
      className={`kb-term__vbtn${verb.tone === "danger" ? " kb-term__vbtn--danger" : ""}`}
      attrs={{
        "data-bar-verb": verb.id,
        ...(attn ? { "data-attn": attn } : {}),
        ...(attn && note ? { "aria-description": note.charAt(0).toUpperCase() + note.slice(1) } : {}),
      }}
      disabled={act.disabled === true}
      {...(act.pressed === undefined ? {} : { "aria-pressed": act.pressed })}
      {...(act.tip ? { titleText: act.tip } : note ? { titleText: `${label}: ${note}` } : {})}
      {...(act.keys ? { keys: act.keys } : {})}
      onClick={act.onClick}
    />
  );
}

/** The desktop title bar. `named` is the terminal's shared row reading, null when there is none. */
function DeskBar({ named, ...props }: DeskBarProps & { named: TermTitle | null }) {
  const { harness, project, phase, caption, progTitle, chips, actions, moreItems, find, readouts, bar, children } = props;
  const rail = useTermRail();
  // In full screen the panels are not on screen: there is no control for what cannot be seen.
  const toggle = props.fullscreen === true ? undefined : rail.railToggle;
  const name = named !== null && named.source !== "fallback" ? named.title : null;
  let dup = false;
  let fullName = name;
  if (name !== null && progTitle && sameTitle(name, progTitle)) {
    dup = true;
    // A capped name hides the longer program title it was cut from: the tooltip keeps the whole of it.
    if (name.endsWith("…")) fullName = bareTitle(progTitle);
  }
  const shownTitle = progTitle && !dup ? progTitle : "";

  // What is on offer now, by id: the panel's verbs plus the icons the header draws itself. The actions
  // slot (Commands, the switcher) is the host's: the measure finds what it holds in the DOM.
  const acts = new Map((bar ?? []).map((a) => [a.id, a]));
  const offered = new Set<string>(acts.keys());
  if (toggle) offered.add("panels");
  if (moreItems) offered.add("more");
  if (children) offered.add("close");
  const offerKey = [...offered].sort().join(" ");
  // An icon that asks for attention stays in the bar: the fold is measured again when one starts or stops asking.
  const held = new Set((bar ?? []).filter((a) => a.attn !== undefined && a.disabled !== true).map((a) => a.id as string));
  const heldKey = [...held].sort().join(" ");

  // Icons fold only where the menu can still reach them. The measure runs before the first paint,
  // again when what is on offer or what takes room changes (the name, an open Find), and once per
  // frame in which the bar or one of its text items changed size (a resize, a web font arriving and
  // changing every `ch`): never per render, and it only reads layout.
  const barRef = useRef<HTMLDivElement | null>(null);
  const canFold = !!moreItems;
  const [given, setGiven] = useState<BarLay>(NOTHING_GIVEN);
  const folded = given.fold;
  const measureRef = useRef<() => void>(() => {});
  // The icon that has the keyboard focus is about to fold: once the fold is committed, More (which
  // holds that verb now) takes the focus, so it never falls to the page.
  const focusMore = useRef(false);
  // An open Find is about to take the whole bar: every other control of the bar goes out of sight,
  // the one with the keyboard focus included, so the Find input takes the focus.
  const focusFind = useRef(false);
  measureRef.current = () => {
    const el = barRef.current;
    const next = el && canFold ? measureBar(el, offered, held) : NOTHING_GIVEN;
    // Read before the fold is applied, while the icon is still there. Only an icon of the toolbar
    // counts: focus in the terminal, the Find box or anywhere else is never touched.
    const active = document.activeElement;
    const icon = active instanceof HTMLElement && el?.querySelector(".kb-term__tools")?.contains(active) ? active.closest("[data-bar-verb]") : null;
    focusMore.current = foldTakes(given.fold, next.fold, icon?.getAttribute("data-bar-verb") ?? null);
    focusFind.current =
      next.find === "over" && given.find !== "over" && active instanceof HTMLElement && !!el?.contains(active) && active.closest(".kb-term__find") === null;
    setGiven((cur) => (sameLay(cur, next) ? cur : next));
  };
  const findOpen = !!find;
  // Find had the whole bar and has just closed: once the bar is laid out again the focus goes back
  // to where Find is opened from, its icon when that is in the bar and More when it is folded.
  const findOver = useRef(false);
  const backFromFind = useRef(false);
  if (findOpen) findOver.current = given.find === "over";
  useLayoutEffect(() => {
    const el = barRef.current;
    const more = el?.querySelector<HTMLElement>('[data-testid="kb-term-more"]') ?? null;
    if (backFromFind.current) {
      backFromFind.current = false;
      focusMore.current = false;
      (el?.querySelector<HTMLElement>('[data-testid="kb-term-find-toggle"]') ?? more)?.focus();
      return;
    }
    if (focusFind.current) {
      focusFind.current = false;
      focusMore.current = false;
      el?.querySelector<HTMLElement>(".kb-term__find input")?.focus();
      return;
    }
    if (!focusMore.current) return;
    focusMore.current = false;
    more?.focus();
  }, [given]);
  useLayoutEffect(() => {
    if (findOpen || !findOver.current) return;
    findOver.current = false;
    backFromFind.current = true;
  }, [findOpen]);
  useLayoutEffect(() => {
    measureRef.current();
  }, [canFold, offerKey, heldKey, name, findOpen]);
  useEffect(() => {
    const el = barRef.current;
    if (!canFold || !el || typeof ResizeObserver === "undefined") return;
    // One observer for the bar and its text items: however many of them change in a frame, one callback.
    const ro = new ResizeObserver(() => measureRef.current());
    ro.observe(el);
    for (const item of leadItems(el)) ro.observe(item);
    return () => ro.disconnect();
  }, [canFold, offerKey, name, findOpen]);

  const mark = barMark(phase, props.needsYou === true, props.working === true, named?.run ?? null);
  // A caption that only repeats what the state pill says adds nothing: the phase word of a state that
  // wears a word ("live" is the pill's working / idle, "ended" its own word), or the pill's word itself.
  // Anything else (connecting, reconnecting in 3s, blocked: x, exited (code 3)) is text.
  const word = stateWord(phase, mark);
  const showCaption = !!caption && caption !== word && !(caption === phase && (phase === "live" || word !== null));

  // An icon held for attention that the narrowest bar folded all the same: its mark moves to More.
  const lostAct = (bar ?? []).find((a) => a.attn !== undefined && a.disabled !== true && folded.includes(a.id));
  const lost = lostAct ? { attn: lostAct.attn as string, what: `${lostAct.label ?? barVerb(lostAct.id).label}${lostAct.hint ? `: ${lostAct.hint}` : ""}` } : null;
  // The two icons that have no menu row of their own get one while they are folded, after the verbs
  // (before the menu's first rule): the switcher's opens the same list, Panels' is the same toggle.
  const menuItems = moreItems ? withFoldRows(moreItems, foldRows(folded, toggle ?? null, barRef)) : undefined;

  const cell = (v: BarVerb): ReactNode => {
    switch (v.id) {
      case "commands":
        // The host's slot sits where Commands does; the Commands button in it folds by CSS (it must stay
        // mounted: it owns the palette and its shortcut, and the menu's Commands row clicks it).
        return actions ? (
          <div className="kb-term__actions" data-testid="kb-term-actions" key="actions">
            {actions}
          </div>
        ) : null;
      case "terminals":
        return null;
      case "panels":
        return toggle && !folded.includes(v.id) ? (
          <IconBtn
            key={v.id}
            label={toggle.open ? "Hide panels" : "Show panels"}
            icon={<Icon.Panel aria-hidden="true" />}
            testId="term-rail-toggle"
            size="sm"
            className="kb-term__vbtn"
            attrs={{ "data-bar-verb": v.id }}
            aria-expanded={toggle.open}
            aria-controls={toggle.controlsId}
            onClick={toggle.toggle}
          />
        ) : null;
      case "more":
        return menuItems ? (
          <Menu
            key={v.id}
            className="kb-term__menu"
            align="end"
            trigger={{
              label: "More",
              icon: <Icon.More aria-hidden="true" />,
              testId: "kb-term-more",
              size: "sm",
              className: "kb-term__vbtn",
              // An icon that asked for attention and had to fold: More asks in its place, and says for what.
              ...(lost ? { titleText: `More (${lost.what})`, attrs: { "data-attn": lost.attn, "aria-description": lost.what } } : {}),
            }}
            items={menuItems}
          />
        ) : null;
      case "close":
        return children ? <Fragment key={v.id}>{children}</Fragment> : null;
      default: {
        const act = acts.get(v.id);
        return act && !folded.includes(v.id) ? <BarButton key={v.id} verb={v} act={act} /> : null;
      }
    }
  };

  return (
    <div
      className="kb-term__bar"
      data-testid="kb-term-bar"
      data-fold={folded.length > 0 ? folded.join(" ") : undefined}
      data-squeeze={given.squeeze.length > 0 ? given.squeeze.join(" ") : undefined}
      data-chips={given.chips === null ? undefined : given.chips}
      data-drop={given.drop.length > 0 ? given.drop.join(" ") : undefined}
      data-find={given.find ?? undefined}
      data-note={given.find !== null && given.note === "short" ? "short" : undefined}
      ref={barRef}
    >
      {name !== null ? (
        // The outer box is what the bar sizes (termState.css); the text box inside ellipsizes. `dir="auto"`:
        // a right-to-left name is cut at its end, not at its beginning. The name is the page's heading.
        <span className="kb-term__name" data-testid="kb-term-name" title={fullName ?? undefined} dir="auto" role="heading" aria-level={1}>
          <span className="kb-term__name-text">{name}</span>
        </span>
      ) : null}
      <span className={`kb-term__heading${name !== null ? " kb-term__heading--sub" : ""}`}>
        {/* A terminal with no name yet is headed by its harness. */}
        <span className="kb-term__harness" data-testid="kb-term-harness" {...(name === null ? { role: "heading", "aria-level": 1 } : {})}>
          {harness}
        </span>
        {project ? (
          <span className="kb-term__project" data-testid="kb-term-project">
            <span className="kb-term__project-text">{project}</span>
          </span>
        ) : null}
      </span>
      <StateDot phase={phase} mark={mark} />
      {shownTitle ? (
        // The outer box is what the bar squeezes; the inner text drops out of it (termState.css)
        // once the box is too narrow to say anything.
        <span className="kb-term__progtitle" data-testid="kb-term-title" title={shownTitle} dir="auto">
          <span className="kb-term__progtitle-text">{shownTitle}</span>
        </span>
      ) : null}
      <StatusChips chips={chips} />
      {showCaption ? (
        <span className="kb-term__caption" data-testid="kb-term-caption">
          {caption}
        </span>
      ) : (
        <span className="kb-term__caption" aria-hidden="true" />
      )}
      {find}
      <div className="kb-term__tools" role="group" aria-label="Terminal actions" data-testid="kb-term-tools">
        {BAR_GROUPS.map((g) => {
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
}

/** The bar for the layout: the phone title bar (`compact`) or the desktop bar, each given the row reading. */
function Bar({ named, compact, phone, ...bar }: TermHeaderProps & { named: TermTitle | null }) {
  if (!compact) return <DeskBar {...bar} named={named} />;
  if (!phone) return null;
  // The automatic name takes the project's place on the phone (the project is in the hub).
  const name = named !== null && named.source !== "fallback" ? named.title : undefined;
  return <PhoneTitleBar harness={bar.harness} project={bar.project} name={name} phase={bar.phase} chips={bar.chips} {...phone} />;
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
  const shared = useContext(QueryClientContext) !== undefined && termId !== "";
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
    stamped.current = { termId, title: progTitle, sid: verified };
  }, [termId, progTitle, sid, presumed]);

  return shared ? <NamedBar termId={termId} {...props} /> : <Bar named={null} {...props} />;
}
