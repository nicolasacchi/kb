import { Icon } from "./icons";
import "./statemark.css";

/** A terminal's state as ONE distinct silhouette (never colour alone): every
 *  state reads in greyscale at 12 px. Each state carries an aria-label; the
 *  row word ("needs you", "ended") is the caller's, not this component's. */
export type StateMarkState = "needs" | "working" | "stalled" | "idle" | "starting" | "ended" | "pinned";

export type StateMarkSize = "sm" | "md" | "lg";

export const STATE_MARK_LABELS: Record<StateMarkState, string> = {
  needs: "needs you",
  working: "working",
  stalled: "stalled",
  idle: "idle",
  starting: "starting",
  ended: "ended",
  pinned: "pinned",
};

/** Box edge in px. The drawings are a 12-unit grid that scales with the box. */
const SIZE_PX: Record<StateMarkSize, number> = { sm: 12, md: 16, lg: 20 };

function Shape({ state, px }: { state: Exclude<StateMarkState, "pinned">; px: number }) {
  const common = { viewBox: "0 0 12 12", width: px, height: px, "aria-hidden": true as const, focusable: false as const };
  switch (state) {
    case "needs":
      // Small dot inside a closed ring: the ring is what pulses. The ring is
      // its own svg, laid over the dot, so the pulse moves a whole box (the
      // compositor's job) and never a shape inside a drawing.
      return (
        <>
          <svg {...common}>
            <circle cx="6" cy="6" r="2.2" fill="currentColor" />
          </svg>
          <svg {...common} className="kb-statemark__pulse">
            <circle className="kb-statemark__ring" cx="6" cy="6" r="4.6" fill="none" stroke="currentColor" strokeWidth="1.2" />
          </svg>
        </>
      );
    case "working":
      // Solid disc inside a broken orbit ring (two arcs, left and right). The
      // whole drawing turns (again a whole box), so the arcs orbit the disc;
      // still, it stays a disc plus ring.
      return (
        <svg {...common}>
          <circle className="kb-statemark__core" cx="6" cy="6" r="3" fill="currentColor" />
          <circle
            className="kb-statemark__ring"
            cx="6"
            cy="6"
            r="5.2"
            fill="none"
            stroke="currentColor"
            strokeWidth="1.2"
            strokeLinecap="round"
            strokeDasharray="9.6 6.736"
            strokeDashoffset="4.8"
          />
        </svg>
      );
    case "stalled":
      // Half-filled disc: the left half solid, the right half empty.
      return (
        <svg {...common}>
          <circle cx="6" cy="6" r="4.4" fill="none" stroke="currentColor" strokeWidth="1.2" />
          <path d="M6 1.6A4.4 4.4 0 0 0 6 10.4Z" fill="currentColor" />
        </svg>
      );
    case "idle":
      // Hollow ring, nothing inside: a stopped terminal looks stopped.
      return (
        <svg {...common}>
          <circle cx="6" cy="6" r="4.3" fill="none" stroke="currentColor" strokeWidth="1.4" />
        </svg>
      );
    case "starting":
      // Dashed ring: six dashes, nothing inside.
      return (
        <svg {...common}>
          <circle cx="6" cy="6" r="4.3" fill="none" stroke="currentColor" strokeWidth="1.4" strokeDasharray="2.25 2.253" />
        </svg>
      );
    case "ended":
      return (
        <svg {...common}>
          <rect x="1.6" y="1.6" width="8.8" height="8.8" rx="1.5" fill="none" stroke="currentColor" strokeWidth="1.2" />
          <path d="M4.2 6h3.6" stroke="currentColor" strokeWidth="1.2" strokeLinecap="round" />
        </svg>
      );
  }
}

/** `still` draws the same mark and never moves it: for a mark that repeats one
 *  already moving beside it (a group header over its rows).
 *  `decorative` hides the mark from assistive tech and leaves out its name: for
 *  a mark whose word is written beside it. */
export function StateMark({
  state,
  size = "sm",
  still = false,
  decorative = false,
}: {
  state: StateMarkState;
  size?: StateMarkSize;
  still?: boolean;
  decorative?: boolean;
}) {
  const px = SIZE_PX[size];
  return (
    <span
      {...(decorative ? { "aria-hidden": true } : { role: "img", "aria-label": STATE_MARK_LABELS[state] })}
      data-state={state}
      data-size={size === "sm" ? undefined : size}
      data-still={still ? "true" : undefined}
      className={`kb-statemark kb-statemark--${state}`}
    >
      {state === "pinned" ? <Icon.Pin width={px} height={px} aria-hidden="true" /> : <Shape state={state} px={px} />}
    </span>
  );
}
