// BHEAD — the terminal header: ONE calm row for the desktop panel and the
// phone chrome. Pure presentational (no fetch, no xterm import): the panel
// owns every value and passes it down.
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

import { useEffect, useRef, useState, type ReactNode } from "react";
import { Icon } from "@kb/ui/icons";
import { IconBtn } from "@kb/ui/IconBtn";
import { Menu, type MenuItem } from "@kb/ui/Menu";
import { StateMark } from "@kb/ui/StateMark";
import type { StatusChip } from "./statusChips";
import { StatusChips } from "./StatusChips";
import { PhoneTitleBar, markFor, type PhoneTitleBarProps } from "./phone/PhoneTitleBar";
import { useTermRail } from "./rail/context";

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
  /** Phone (`compact`) only: everything the title bar needs beyond harness, project, phase and chips. */
  phone?: Omit<PhoneTitleBarProps, "harness" | "project" | "phase" | "chips">;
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
 * True when a status chip is ellipsized for lack of ROOM (its content is wider
 * than its box and the box is below the chip's own max-width: a very long
 * branch name is capped by its own rule and folding the verbs would not help).
 */
export function chipsTruncated(bar: Element): boolean {
  for (const el of Array.from(bar.querySelectorAll<HTMLElement>(".kb-term__schip"))) {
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
 * re-truncate the chips.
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

/** The words the state wears: only "needs you" and "ended" earn text; every other state is its shape. */
function StateDot({ phase, needsYou, working }: { phase: HeaderPhase; needsYou: boolean; working: boolean }) {
  const mark = markFor(phase === "blocked" ? "live" : phase, needsYou || phase === "blocked", working);
  const word = mark === "needs" ? "needs you" : mark === "ended" ? "ended" : null;
  return (
    <span
      className={`kb-term__state kb-term__state--${phase}`}
      data-testid="kb-term-state"
      data-phase={phase}
      data-mark={mark}
      title={phase}
    >
      <StateMark state={mark} />
      {word ? <span className="kb-term__state-word">{word}</span> : null}
    </span>
  );
}

export function TermHeader(props: TermHeaderProps) {
  const { harness, project, phase, caption, progTitle, chips, actions, phone, moreItems, find, readouts, foldable, compact, children } = props;
  const needsYou = props.needsYou === true;
  const working = props.working === true;
  const rail = useTermRail();
  const barRef = useRef<HTMLDivElement | null>(null);
  const verbsRef = useRef<HTMLSpanElement | null>(null);
  const [folded, setFoldedState] = useState(false);
  // The measure callback reads these refs (never a setState updater): the width the bar
  // had when it folded, the width the verbs need, and the current fold state.
  const foldedRef = useRef(false);
  const foldWidth = useRef(0);
  const verbsWidth = useRef(0);
  const measureRef = useRef<() => void>(() => {});
  const canFold = !compact && !!moreItems && !!foldable;
  useEffect(() => {
    const bar = barRef.current;
    if (!canFold || !bar || typeof ResizeObserver === "undefined") return;
    const measure = () => {
      const cur = foldedRef.current;
      const w = bar.clientWidth;
      const verbs = cur ? verbsWidth.current : verbsWidthOf(bar, verbsRef.current);
      const next = nextFolded(cur, cur ? false : chipsTruncated(bar), w, foldWidth.current, verbs);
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
  // not fire when the bar's own width did not change), so a re-truncated chip row folds
  // again at once instead of staying cut off.
  useEffect(() => {
    if (!folded) measureRef.current();
  }, [folded]);
  const inMenu = canFold && folded;
  const actionsEl = actions ? (
    <div className="kb-term__actions" data-testid="kb-term-actions">
      {actions}
    </div>
  ) : null;

  if (compact) {
    return phone ? <PhoneTitleBar harness={harness} project={project} phase={phase} chips={chips} {...phone} /> : null;
  }

  const toggle = rail.railToggle;
  // A caption that only repeats the phase word adds nothing: "live" is the mark, and "needs you" / "ended"
  // are already in the state word. Anything else (reconnecting in 3s, blocked: x, exited (code 3)) is text.
  const mark = markFor(phase === "blocked" ? "live" : phase, needsYou || phase === "blocked", working);
  const wordShown = mark === "needs" || mark === "ended";
  const showCaption = !!caption && !(caption === phase && (phase === "live" || wordShown));

  return (
    <div className="kb-term__bar" data-testid="kb-term-bar" data-folded={inMenu ? "1" : undefined} ref={barRef}>
      <span className="kb-term__heading">
        <span className="kb-term__harness" data-testid="kb-term-harness">
          {harness}
        </span>
        {project ? (
          <span className="kb-term__project" data-testid="kb-term-project">
            {project}
          </span>
        ) : null}
      </span>
      <StateDot phase={phase} needsYou={needsYou} working={working} />
      {progTitle ? (
        <span className="kb-term__progtitle" data-testid="kb-term-title" title={progTitle}>
          {progTitle}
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
      {actionsEl}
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
