// BHEAD — the terminal header: ONE calm row for the desktop panel and the
// phone chrome. Pure presentational (no fetch, no xterm import): the panel
// owns every value and passes it down.
//
// Slots (typed extension points other units fill without editing the panel):
//   `actions`  left of the pane verbs (command palette, terminal switcher);
//   `extra`    phone only: the host's controls (End, switcher) in their own row;
//   `children` the pane verbs (Find, Full screen, Close; Read/A-/A+ on a phone);
//   `more`     secondary readouts (grid, font, cropped, typing) in a disclosure.
// The status chips (`StatusChips`) are the single home of the typed live status.

import { useEffect, useRef, useState, type ReactNode } from "react";
import type { StatusChip } from "./statusChips";

export type HeaderPhase = string;

/** The chips row. Renders nothing at all when there are no chips. */
export function StatusChips({ chips }: { chips: StatusChip[] }) {
  if (chips.length === 0) return null;
  return (
    <ul className="kb-term__chips" data-testid="kb-term-status-chips">
      {chips.map((c) => (
        <li key={c.id} className={`kb-term__schip kb-term__schip--${c.id}`} data-chip={c.id} title={c.title}>
          {c.label}
        </li>
      ))}
    </ul>
  );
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
  extra?: ReactNode;
  more?: ReactNode;
  /** CVVIEW: the Conversation entry and the Raw terminal switch, rendered inside the More menu after `more`. */
  conversation?: ReactNode;
  /**
   * VIS2: verbs that fold into the More menu under width pressure (desktop only).
   * Called with where to render them; each verb renders exactly once, so test ids
   * stay unique. Without a `more` menu they always stay in the bar.
   */
  foldable?: (placement: "bar" | "menu") => ReactNode;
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

function StateDot({ phase, compact }: { phase: HeaderPhase; compact: boolean }) {
  return (
    <span
      className={`kb-term__state kb-term__state--${phase}${compact ? " kb-term__state--compact" : ""}`}
      data-testid="kb-term-state"
      data-phase={phase}
      title={phase}
    >
      <span className="kb-term__dot" aria-hidden="true" />
      {compact ? <span className="kb-term__sr">{phase}</span> : <span className="kb-term__state-word">{phase}</span>}
    </span>
  );
}

export function TermHeader(props: TermHeaderProps) {
  const { harness, project, phase, caption, progTitle, chips, actions, extra, more, conversation, foldable, compact, children } = props;
  const barRef = useRef<HTMLDivElement | null>(null);
  const moreRef = useRef<HTMLDetailsElement | null>(null);
  const verbsRef = useRef<HTMLSpanElement | null>(null);
  const [folded, setFoldedState] = useState(false);
  // The measure callback reads these refs (never a setState updater): the width the bar
  // had when it folded, the width the verbs need, and the current fold state.
  const foldedRef = useRef(false);
  const foldWidth = useRef(0);
  const verbsWidth = useRef(0);
  const measureRef = useRef<() => void>(() => {});
  const canFold = !compact && !!more && !!foldable;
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
    return (
      <>
        <div className="kb-term-phone__bar">
          <span className="kb-term__heading">
            <span className="kb-term-phone__title" data-testid="kb-term-phone-title">
              {harness}
            </span>
            {project ? (
              <span className="kb-term__project" data-testid="kb-term-project">
                {project}
              </span>
            ) : null}
          </span>
          <StateDot phase={phase} compact />
          <span className="kb-term-phone__spacer" />
          {children}
        </div>
        {actionsEl || extra ? (
          <div className="kb-term-phone__extra" data-testid="kb-term-phone-extra">
            {actionsEl}
            {extra}
          </div>
        ) : null}
      </>
    );
  }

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
      <StateDot phase={phase} compact={false} />
      {progTitle ? (
        <span className="kb-term__progtitle" data-testid="kb-term-title" title={progTitle}>
          {progTitle}
        </span>
      ) : null}
      <StatusChips chips={chips} />
      {/* VIS2: the state word beside the dot already says the phase: only a DIFFERENT caption
          (reconnecting in 3s, blocked: x, exited (code 3)) earns its own text. */}
      {caption && caption !== phase ? (
        <span className="kb-term__caption" data-testid="kb-term-caption">
          {caption}
        </span>
      ) : (
        <span className="kb-term__caption" aria-hidden="true" />
      )}
      {more ? (
        <details className="kb-term__more" data-testid="kb-term-more" ref={moreRef}>
          <summary className="kb-term__btn">More</summary>
          <div
            className="kb-term__more-body"
            onClick={(e) => {
              // A folded verb was chosen: the menu has done its job.
              if (inMenu && (e.target as Element).closest("button")) moreRef.current?.removeAttribute("open");
            }}
          >
            {more}
            {conversation}
            {inMenu ? foldable?.("menu") : null}
          </div>
        </details>
      ) : null}
      {actionsEl}
      {inMenu || !foldable ? null : (
        // display: contents keeps the verbs flex items of the bar (layout-neutral); the wrapper
        // only lets the header measure what the verbs take before it folds them.
        <span ref={verbsRef} style={{ display: "contents" }}>
          {foldable("bar")}
        </span>
      )}
      {children}
    </div>
  );
}
