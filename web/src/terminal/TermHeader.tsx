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
  /**
   * VIS2: verbs that fold into the More menu under width pressure (desktop only).
   * Called with where to render them; each verb renders exactly once, so test ids
   * stay unique. Without a `more` menu they always stay in the bar.
   */
  foldable?: (placement: "bar" | "menu") => ReactNode;
  compact: boolean;
  children?: ReactNode;
}

/** The bar must grow this much past its fold width before the verbs come back (no flapping). */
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

/** Fold decision, pure: fold on truncation; unfold only once the bar is UNFOLD_MARGIN_PX wider than at fold time. */
export function nextFolded(folded: boolean, truncated: boolean, width: number, foldWidth: number): boolean {
  if (!folded) return truncated;
  return width >= foldWidth + UNFOLD_MARGIN_PX ? false : true;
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
  const { harness, project, phase, caption, progTitle, chips, actions, extra, more, foldable, compact, children } = props;
  const barRef = useRef<HTMLDivElement | null>(null);
  const moreRef = useRef<HTMLDetailsElement | null>(null);
  const [folded, setFolded] = useState(false);
  const foldWidth = useRef(0);
  const canFold = !compact && !!more && !!foldable;
  useEffect(() => {
    const bar = barRef.current;
    if (!canFold || !bar || typeof ResizeObserver === "undefined") return;
    const measure = () => {
      setFolded((cur) => {
        const w = bar.clientWidth;
        const next = nextFolded(cur, chipsTruncated(bar), w, foldWidth.current);
        if (next && !cur) foldWidth.current = w;
        return next;
      });
    };
    const ro = new ResizeObserver(measure);
    ro.observe(bar);
    measure();
    return () => ro.disconnect();
  }, [canFold, chips]);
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
            {inMenu ? foldable?.("menu") : null}
          </div>
        </details>
      ) : null}
      {actionsEl}
      {inMenu ? null : foldable?.("bar")}
      {children}
    </div>
  );
}
