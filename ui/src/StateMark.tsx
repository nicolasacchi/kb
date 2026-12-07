import { Icon } from "./icons";
import "./statemark.css";

/** A terminal's state as ONE distinct shape (never colour alone), phone-only.
 *  Each state carries an aria-label; the row word ("needs you", "ended") is the
 *  caller's, not this component's. */
export type StateMarkState = "needs" | "working" | "idle" | "ended" | "pinned";

export const STATE_MARK_LABELS: Record<StateMarkState, string> = {
  needs: "needs you",
  working: "working",
  idle: "idle",
  ended: "ended",
  pinned: "pinned",
};

function Shape({ state }: { state: Exclude<StateMarkState, "pinned"> }) {
  const common = { viewBox: "0 0 8 8", width: 8, height: 8, "aria-hidden": true as const, focusable: false as const };
  switch (state) {
    case "needs":
      // Filled dot inside a ring: the ring is what pulses.
      return (
        <svg {...common}>
          <circle className="kb-statemark__ring" cx="4" cy="4" r="3.4" fill="none" stroke="currentColor" strokeWidth="1" />
          <circle cx="4" cy="4" r="2" fill="currentColor" />
        </svg>
      );
    case "working":
      return (
        <svg {...common}>
          <circle className="kb-statemark__core" cx="4" cy="4" r="3.2" fill="currentColor" />
        </svg>
      );
    case "idle":
      return (
        <svg {...common}>
          <circle cx="4" cy="4" r="2.6" fill="none" stroke="currentColor" strokeWidth="1.2" />
        </svg>
      );
    case "ended":
      return (
        <svg {...common}>
          <rect x="1" y="1" width="6" height="6" rx="1" fill="none" stroke="currentColor" strokeWidth="1" />
          <path d="M2.8 4h2.4" stroke="currentColor" strokeWidth="1" strokeLinecap="round" />
        </svg>
      );
  }
}

export function StateMark({ state }: { state: StateMarkState }) {
  return (
    <span
      role="img"
      aria-label={STATE_MARK_LABELS[state]}
      data-state={state}
      className={`kb-statemark kb-statemark--${state}`}
    >
      {state === "pinned" ? <Icon.Pin width={12} height={12} aria-hidden="true" /> : <Shape state={state} />}
    </span>
  );
}
