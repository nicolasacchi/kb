// PHUI-TERM - the phone terminal's ONE title bar (45 px: 44 plus a hairline). It replaces the old three rows
// (title and verbs, the End/switcher row, the state caption row).
//
//   [state mark] [name block: name, "harness · model" line, 3 px context bar] [Terminals] [reading] [More] | [Hide panel]
//
// The reading slot is ONE button: the Conversation view where the terminal has a conversation to read (Read
// mode is a row of the More sheet there), else Read mode. A fifth icon would leave the name no room on a
// 360 px phone.
//
// The name is the terminal's automatic name when it has one (TERMUI: the same name the desktop bar leads
// with, the hub and the switcher show), else its project, else the harness. With an automatic name the
// project is not shown here at all: it is in the hub.
//
// Everything a verb used to put here is either one of the four icon buttons or a row of the More sheet. There is
// no text button. Every icon-only control carries a stable `aria-label` AND `title`, and names itself on a long
// press (`IconBtn`). The state caption survives as a visually hidden status (`kb-term-caption`), the typed chips
// (model, context, cost, mode, branch) and the grid size surface in the transient status line a tap on the name
// block shows for STATUS_LINE_MS, the touch replacement for a tooltip.
//
// Pure presentation: no fetch, no xterm. The panel and PhoneTerminal own every value.

import { useEffect, useRef, useState, type ReactNode, type Ref } from "react";
import { Icon } from "@kb/ui/icons";
import { StateMark, type StateMarkState } from "@kb/ui/StateMark";
import { StatusChips } from "../StatusChips";
import type { StatusChip } from "../statusChips";
import type { RunState } from "../hub/runState";
import { focusTerminal, isLeaveKey } from "../barFocus";
import { NOT_FOUND, phaseWord } from "../phaseWord";
import { IconBtn } from "./IconBtn";

/** How long the tap-for-status line stays. */
export const STATUS_LINE_MS = 4000;
/** The context bar turns warn from this many percent. */
export const CTX_WARN_PCT = 80;
/**
 * The phase of a terminal that is not connected here (its conversation is shown alone): what is known of it is what
 * the list and the live status say, and where those say nothing a title bar shows no state.
 */
export const LISTED = "listed";
export const LISTED_WORD = "not connected";

export interface PhoneTitleBarProps {
  harness: string;
  project?: string | undefined;
  /** The terminal's automatic name (never the fallback): shown in the project's place. */
  name?: string | undefined;
  phase: string;
  chips: StatusChip[];
  /** The terminal's row reading, null when there is none (`useTermTitle`). */
  run?: RunState | null;
  /** The bound session is blocked on the operator (live-status beat, never terminal bytes). */
  needsYou?: boolean;
  /** The live row says the agent is working (otherwise a live terminal is idle). */
  working?: boolean;
  /** Context window used, 0..100, or null when unknown. */
  contextPct?: number | null;
  /** The state sentence ("live", "reconnecting in 3s"): visually hidden, announced by the panel's own region. */
  caption?: string;
  grid?: { cols: number; rows: number } | null;
  cropped?: boolean;
  /** The host's switcher (an icon-only trigger that opens a sheet). */
  switcher?: ReactNode;
  /** The presumed-binding chip, rendered inside the name block's second line. */
  binding?: ReactNode;
  mode: "watch" | "read";
  onMode: (m: "watch" | "read") => void;
  /** The terminal's Conversation view; absent = none to read, and the slot is Read mode. */
  conversation?: { open: boolean; toggle: () => void } | undefined;
  moreOpen: boolean;
  onMore: () => void;
  moreRef?: Ref<HTMLButtonElement>;
  onClose?: (() => void) | undefined;
}

/**
 * The ONE state a title bar shows, on the desktop, on the phone and in the full screen reader. Ended and the
 * connection phases are the stream's own (`phase`): a terminal that refused us asks nothing, and a lapsed login
 * ends nothing. On a live terminal the shared row's run state (`run`) decides, the same reading the rows and the
 * rail marks show, with two exceptions: the panel's blocked signal (`needsYou`) is fresher than the row, and
 * `working` speaks when there is no row. A row that says "ended" wins over both: the page was opened after the
 * program ended (its screen still streams), and one that died while it asked leaves its question behind. A
 * stale row says nothing here (`useTermTitle`). A terminal that is not connected here (`LISTED`) reads like a live one.
 */
export function markFor(phase: string, needsYou: boolean, working: boolean, run: RunState | null): StateMarkState {
  if (phase === "ended") return "ended";
  if (phase !== "live" && phase !== LISTED) return "idle";
  if (needsYou && run !== "ended") return "needs";
  return run ?? (working ? "working" : "idle");
}

/** Nothing says what the terminal does, and there is no connection to speak of: no state is to be shown. */
export function stateUnknown(phase: string, needsYou: boolean, working: boolean, run: RunState | null): boolean {
  return phase === LISTED && run === null && !needsYou && !working;
}

/** The pure context-bar reading: a clamped width and whether it has crossed the warn line. */
export function ctxBar(pct: number | null | undefined): { width: number; warn: boolean } | null {
  if (typeof pct !== "number" || !Number.isFinite(pct) || pct < 0) return null;
  const width = Math.min(100, Math.round(pct));
  return { width, warn: width >= CTX_WARN_PCT };
}

/** A press on the bar must never move focus: with direct typing the proxy holds the soft keyboard. */
const keepFocus = {
  onPointerDown: (e: { preventDefault(): void }) => e.preventDefault(),
  onMouseDown: (e: { preventDefault(): void }) => e.preventDefault(),
};

export function PhoneTitleBar(props: PhoneTitleBarProps) {
  const { harness, project, phase, chips, run = null, needsYou = false, working = false, contextPct = null, caption, grid = null, cropped = false } = props;
  const [status, setStatus] = useState(false);
  const timer = useRef<ReturnType<typeof setTimeout> | null>(null);
  useEffect(
    () => () => {
      if (timer.current) clearTimeout(timer.current);
    },
    [],
  );
  const toggleStatus = (): void => {
    if (timer.current) clearTimeout(timer.current);
    timer.current = null;
    if (status) {
      setStatus(false);
      return;
    }
    setStatus(true);
    timer.current = setTimeout(() => {
      timer.current = null;
      setStatus(false);
    }, STATUS_LINE_MS);
  };
  const own = props.name || project;
  const name = own || harness;
  const model = chips.find((c) => c.id === "model")?.label;
  // The second line: what the name does not already say. Without a name or a project the name IS the harness.
  // A session that is no longer saved, or whose plan is nearly or wholly used, says so there, in the model's
  // place: the chips are a tap away.
  const unsaved = chips.find((c) => c.id === "save")?.label;
  const limit = chips.find((c) => c.id === "limit")?.label;
  // Not connected: the bar says what the connection does, in the model's place, and the mark is only
  // a drawing (it would read "idle", which nothing knows then).
  const connected = phase === "live" || phase === LISTED || phase === "ended";
  const word = connected ? null : phaseWord(phase, caption?.endsWith(NOT_FOUND) ? NOT_FOUND : null);
  const line = [word, own ? harness : null, unsaved ?? limit ?? (connected ? model : null) ?? null].filter((x): x is string => !!x).join(" · ");
  const ctx = ctxBar(contextPct);
  const mark = markFor(phase, needsYou, working, run);
  return (
    <div
      className="kb-term-phone__bar kb-term-phone__tb"
      data-testid="kb-term-phone-bar"
      // F6 on the title bar goes back to the terminal's input, when direct typing has one (barFocus.ts).
      onKeyDown={(e) => {
        if (isLeaveKey(e) && focusTerminal(e.currentTarget.closest('[data-testid="kb-terminal"]'))) e.preventDefault();
      }}
    >
      <span className="kb-term-phone__mark" data-testid="kb-term-state" data-phase={phase}>
        {stateUnknown(phase, needsYou, working, run) ? null : <StateMark state={mark} decorative={!connected} />}
      </span>
      {/* The terminal's name is the page's heading. It stands around the button, never in it: a button's content
          has no roles of its own. `contents`: the name block stays the bar's own flex item. */}
      <div role="heading" aria-level={1} aria-label={name} style={{ display: "contents" }}>
        {/* The whole block is ONE control (a tap shows the status line): it is 44 px tall and as wide as the room
            allows, so it is a real touch target, and a keyboard or screen-reader user reaches it as a button. */}
        <div
          className="kb-term-phone__nameblock"
          data-testid="kb-term-phone-name"
          role="button"
          tabIndex={0}
          aria-expanded={status}
          {...keepFocus}
          onClick={toggleStatus}
          onKeyDown={(e) => {
            if (e.key !== "Enter" && e.key !== " ") return;
            e.preventDefault();
            toggleStatus();
          }}
        >
          {/* dir="auto": a right-to-left name is cut at its end, not at its beginning. */}
          <span className="kb-term-phone__title" data-testid="kb-term-phone-title" dir="auto">
            {name}
          </span>
          <span className="kb-term-phone__line">
            <span className="kb-term-phone__linetext" data-testid="kb-term-phone-line">
              {line}
            </span>
            {props.binding}
          </span>
          {ctx ? (
            <span className="kb-term-phone__ctx" data-testid="kb-term-phone-ctx" data-warn={ctx.warn ? "1" : undefined} aria-hidden="true">
              <span className="kb-term-phone__ctx-fill" style={{ width: `${ctx.width}%` }} />
            </span>
          ) : null}
        </div>
      </div>
      <span className="kb-term__sr" data-testid="kb-term-caption">
        {caption ?? phase}
      </span>
      {props.switcher ? (
        <span className="kb-term-phone__tb-switch" data-testid="kb-term-phone-switcher">
          {props.switcher}
        </span>
      ) : null}
      {props.conversation ? (
        <IconBtn
          className="kb-term-phone__ib"
          testId="kb-term-phone-conv-btn"
          label="Conversation"
          icon={<Icon.Comment aria-hidden="true" />}
          aria-pressed={props.conversation.open}
          {...keepFocus}
          onClick={props.conversation.toggle}
        />
      ) : (
        <IconBtn
          className="kb-term-phone__ib"
          testId="kb-term-phone-mode"
          label="Read mode"
          icon={<Icon.BookOpen aria-hidden="true" />}
          aria-pressed={props.mode === "read"}
          {...keepFocus}
          onClick={() => props.onMode(props.mode === "watch" ? "read" : "watch")}
        />
      )}
      <IconBtn
        ref={props.moreRef}
        className="kb-term-phone__ib kb-term-phone__more"
        testId="kb-term-phone-more"
        label="More"
        icon={<Icon.More aria-hidden="true" />}
        aria-haspopup="dialog"
        aria-expanded={props.moreOpen}
        data-cropped={cropped ? "1" : undefined}
        {...keepFocus}
        onClick={props.onMore}
      />
      <span className="kb-term-phone__tb-rule" aria-hidden="true" />
      {props.onClose ? (
        <IconBtn
          className="kb-term-phone__ib"
          testId="kb-term-close"
          label="Hide panel"
          icon={<Icon.ChevDown aria-hidden="true" />}
          onClick={props.onClose}
        />
      ) : null}
      {status ? (
        <div className="kb-term-phone__statusline" data-testid="kb-term-phone-status" role="status">
          <StatusChips chips={chips} />
          {grid ? (
            <span className="kb-term__chip" data-testid="kb-term-phone-grid">
              {grid.cols}x{grid.rows}
            </span>
          ) : null}
          {cropped ? (
            <span className="kb-term-phone__crop" data-testid="kb-term-phone-cropped">
              cropped
            </span>
          ) : null}
        </div>
      ) : null}
    </div>
  );
}
