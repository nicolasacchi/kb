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
//   `actions`   left of the pane verbs (command palette, terminal switcher);
//   `phone`     phone only (`compact`): the title bar's own props (PHUI-TERM: one 45 px bar, four icon
//               buttons; every other verb is a row of the More sheet), see `phone/PhoneTitleBar`;
//   `children`  the pane verbs (Close);
//   `moreItems` DK-TERM-A: the More `Menu`'s rows (see `moreVerbs.ts` for the order);
//   `find`      DK-TERM-A: the Find UI, rendered inside the bar while it is open;
//   `readouts`  the grid / font / input / cropped readouts, always in the DOM (hidden), shown by the menu.
// The status chips (`StatusChips`) are the single home of the typed live status.

import { useContext, useEffect, useRef, useState, type ReactNode } from "react";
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
import "./termState.css";

export type HeaderPhase = string;

export { StatusChips };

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
  /**
   * VIS2: the pane verbs that fold away under width pressure (desktop only). Every folded verb is also a row
   * of the More menu (`moreItems`), so folding hides the bar copy and loses nothing. Without `moreItems` they
   * always stay in the bar.
   */
  foldable?: () => ReactNode;
  compact: boolean;
  children?: ReactNode;
}

/**
 * Floor of the hysteresis: the bar must grow at least this much past its fold width
 * before the verbs come back, even when their measured width is unknown (0).
 */
export const UNFOLD_MARGIN_PX = 48;

/**
 * True when the bar is short of ROOM for the text it should show whole: a status chip
 * has dropped out of the chips row (termState.css lets a chip that does not fit wrap
 * out of the one visible line instead of becoming a stub: it then sits a line below
 * the row's top), or a chip or the automatic name is ellipsized while its box is below
 * its own max-width (a very long branch or name is capped by its own rule, and folding
 * the verbs would not help that). The name's text box (`kb-term__name-text`) is the
 * one that ellipsizes and carries the cap.
 */
export function barCut(bar: Element): boolean {
  const row = bar.querySelector<HTMLElement>(".kb-term__chips");
  const chips = Array.from(bar.querySelectorAll<HTMLElement>(".kb-term__schip"));
  if (row && chips.some((el) => el.offsetTop - row.offsetTop > el.offsetHeight / 2)) return true;
  const name = bar.querySelector<HTMLElement>(".kb-term__name-text");
  for (const el of name ? [...chips, name] : chips) {
    if (el.scrollWidth <= el.clientWidth) continue;
    const cap = parseFloat(getComputedStyle(el).maxWidth);
    const atCap = Number.isFinite(cap) && el.clientWidth + 3 >= cap;
    if (!atCap) return true;
  }
  return false;
}

/**
 * Fold decision, pure: fold on truncation; unfold only once the bar has room for what
 * it had at fold time PLUS the folded verbs (`verbsWidth`, measured before folding),
 * never by less than UNFOLD_MARGIN_PX. Anything smaller would put the verbs back and
 * cut the chips or the name again.
 */
export function nextFolded(
  folded: boolean,
  truncated: boolean,
  width: number,
  foldWidth: number,
  verbsWidth = 0,
): boolean {
  if (!folded) return truncated;
  return width >= foldWidth + Math.max(verbsWidth, UNFOLD_MARGIN_PX) ? false : true;
}

/** The width the in-bar verbs take: their boxes plus one flex gap each. Layout-neutral read. */
export function verbsWidthOf(bar: Element, verbs: Element | null): number {
  if (!verbs) return 0;
  const gap = parseFloat(getComputedStyle(bar).columnGap);
  const g = Number.isFinite(gap) ? gap : 0;
  return Array.from(verbs.children).reduce((sum, el) => sum + ((el as HTMLElement).offsetWidth || 0) + g, 0);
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

/** The desktop title bar. `named` is the terminal's shared row reading, null when there is none. */
function DeskBar({ named, ...props }: DeskBarProps & { named: TermTitle | null }) {
  const { harness, project, phase, caption, progTitle, chips, actions, moreItems, find, readouts, foldable, children } = props;
  const rail = useTermRail();
  const name = named !== null && named.source !== "fallback" ? named.title : null;
  let dup = false;
  let fullName = name;
  if (name !== null && progTitle && sameTitle(name, progTitle)) {
    dup = true;
    // A capped name hides the longer program title it was cut from: the tooltip keeps the whole of it.
    if (name.endsWith("…")) fullName = bareTitle(progTitle);
  }
  const shownTitle = progTitle && !dup ? progTitle : "";

  const barRef = useRef<HTMLDivElement | null>(null);
  const verbsRef = useRef<HTMLSpanElement | null>(null);
  const [folded, setFoldedState] = useState(false);
  // The measure callback reads these refs (never a setState updater): the width the bar
  // had when it folded, the width the verbs need, and the current fold state.
  const foldedRef = useRef(false);
  const foldWidth = useRef(0);
  const verbsWidth = useRef(0);
  const measureRef = useRef<() => void>(() => {});
  const canFold = !!moreItems && !!foldable;
  useEffect(() => {
    const bar = barRef.current;
    if (!canFold || !bar || typeof ResizeObserver === "undefined") return;
    const measure = () => {
      const cur = foldedRef.current;
      const w = bar.clientWidth;
      const verbs = cur ? verbsWidth.current : verbsWidthOf(bar, verbsRef.current);
      const next = nextFolded(cur, cur ? false : barCut(bar), w, foldWidth.current, verbs);
      if (next === cur) return;
      if (next) {
        foldWidth.current = w;
        verbsWidth.current = verbs;
      }
      foldedRef.current = next;
      setFoldedState(next);
    };
    measureRef.current = measure;
    const ro = new ResizeObserver(measure);
    ro.observe(bar);
    measure();
    return () => ro.disconnect();
  }, [canFold, chips]);
  // After an unfold the verbs are back in the bar: measure again (a ResizeObserver does
  // not fire when the bar's own width did not change), so a chip row or a name that is
  // cut again folds again at once instead of staying cut off.
  useEffect(() => {
    if (!folded) measureRef.current();
  }, [folded]);
  // The name and the program title take room without changing the bar's width, so nothing else
  // would notice: measure again when either appears, changes or goes. The program title is
  // compared without its leading status glyph, so a spinner frame measures nothing.
  const titleKey = bareTitle(shownTitle);
  useEffect(() => {
    measureRef.current();
  }, [name, titleKey]);
  const inMenu = canFold && folded;

  const toggle = rail.railToggle;
  const mark = barMark(phase, props.needsYou === true, props.working === true, named?.run ?? null);
  // A caption that only repeats what the state pill says adds nothing: the phase word of a state that
  // wears a word ("live" is the pill's working / idle, "ended" its own word), or the pill's word itself.
  // Anything else (connecting, reconnecting in 3s, blocked: x, exited (code 3)) is text.
  const word = stateWord(phase, mark);
  const showCaption = !!caption && caption !== word && !(caption === phase && (phase === "live" || word !== null));

  return (
    <div className="kb-term__bar" data-testid="kb-term-bar" data-folded={inMenu ? "1" : undefined} ref={barRef}>
      {name !== null ? (
        // The outer box is what the bar sizes (termState.css); the text box inside ellipsizes. `dir="auto"`:
        // a right-to-left name is cut at its end, not at its beginning.
        <span className="kb-term__name" data-testid="kb-term-name" title={fullName ?? undefined} dir="auto">
          <span className="kb-term__name-text">{name}</span>
        </span>
      ) : null}
      <span className={`kb-term__heading${name !== null ? " kb-term__heading--sub" : ""}`}>
        <span className="kb-term__harness" data-testid="kb-term-harness">
          {harness}
        </span>
        {project ? (
          <span className="kb-term__project" data-testid="kb-term-project">
            {project}
          </span>
        ) : null}
      </span>
      <StateDot phase={phase} mark={mark} />
      {shownTitle ? (
        // The outer box is what the bar squeezes; the inner text drops out of it (termState.css)
        // once the box is too narrow to say anything.
        <span className="kb-term__progtitle" data-testid="kb-term-title" title={shownTitle}>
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
      {actions ? (
        <div className="kb-term__actions" data-testid="kb-term-actions">
          {actions}
        </div>
      ) : null}
      {inMenu || !foldable ? null : (
        // display: contents keeps the verbs flex items of the bar (layout-neutral); the wrapper
        // only lets the header measure what the verbs take before it folds them.
        <span ref={verbsRef} style={{ display: "contents" }}>
          {foldable()}
        </span>
      )}
      {moreItems ? (
        <Menu
          className="kb-term__menu"
          align="end"
          trigger={{
            label: "More",
            icon: <Icon.More aria-hidden="true" />,
            testId: "kb-term-more",
            size: "sm",
            className: "kb-term__vbtn",
          }}
          items={moreItems}
        />
      ) : null}
      {readouts ? (
        <span className="kb-term__readouts" data-testid="kb-term-readouts" hidden>
          {readouts}
        </span>
      ) : null}
      {toggle ? (
        <IconBtn
          label={toggle.open ? "Hide panels" : "Show panels"}
          icon={<Icon.Panel aria-hidden="true" />}
          testId="term-rail-toggle"
          size="sm"
          className="kb-term__vbtn"
          aria-expanded={toggle.open}
          aria-controls={toggle.controlsId}
          onClick={toggle.toggle}
        />
      ) : null}
      {children}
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
  useEffect(() => {
    if (termId && progTitle) rememberOscTitle(termId, progTitle, presumed === true ? null : sid);
  }, [termId, progTitle, sid, presumed]);

  return shared ? <NamedBar termId={termId} {...props} /> : <Bar named={null} {...props} />;
}
