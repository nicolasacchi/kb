// When a visit to a session begins and ends, and which looks leave a mark. Pure: `looked.ts` says what the page
// shows and when the operator last did something, and keeps what comes out.
//
//   * The operator is THERE while the terminal is in sight and they pressed a key, moved the pointer or turned the
//     wheel within IDLE_MS. After that they are away, since the moment that time was over.
//   * A VISIT goes on through an absence shorter than BACK_MS: a glance at another window, a session whose binding
//     is lost for a moment. After a longer one the next visit begins, with the mark that is stored then.
//   * A LOOK is the time they are there and what shows stands at its end. It leaves a mark once it lasted
//     LOOK_MIN_MS, so passing through is no look; again when the newest turn is another one, at most every
//     MARK_EVERY_MS; and when it ends.

export const IDLE_MS = 5 * 60_000;
export const BACK_MS = 60_000;
export const LOOK_MIN_MS = 1_500;
export const MARK_EVERY_MS = 10_000;

export interface LookedMark {
  /** Epoch milliseconds. */
  readonly at: number;
  /** The newest turn the conversation showed; null when the terminal's own screen was looked at. */
  readonly turn: string | null;
}

export interface Visit {
  /** The mark when the visit began; null on the first visit ever. */
  readonly from: LookedMark | null;
  /** Epoch milliseconds. */
  readonly start: number;
}

export interface Presence {
  /** The visit that goes on, or the last one. */
  readonly visit: Visit | null;
  /** Since when the operator is away; null while they are there. */
  readonly away: number | null;
  /** The look that goes on: since when, the newest turn seen, and the mark it left last. */
  readonly look: { readonly since: number; readonly turn: string | null; readonly left: LookedMark | null } | null;
}

/** A session nobody has visited. */
export const NOBODY: Presence = { visit: null, away: 0, look: null };

export interface Sight {
  /** The terminal is in front of whoever sits there: page visible, window focused, pane not covered. */
  readonly shown: boolean;
  readonly atEnd: boolean;
  /** The newest turn that shows; null when it is not known. */
  readonly turn: string | null;
  /** The operator's last key, pointer or wheel. */
  readonly input: number;
}

export interface Step {
  readonly presence: Presence;
  /** To be stored now. */
  readonly mark: LookedMark | null;
  /** When to ask again if nothing changes before; null: never. */
  readonly wake: number | null;
}

/** `stored`: the session's mark, read only when a visit begins. */
export function step(was: Presence, now: number, sight: Sight, stored: () => LookedMark | null): Step {
  const idleAt = sight.input + IDLE_MS;
  const there = sight.shown && now < idleAt;
  // A machine that slept notices late that nobody is there.
  const end = Math.min(now, idleAt);

  const away = there ? null : (was.away ?? end);
  const goesOn = !there || (was.visit !== null && (was.away === null || now - was.away < BACK_MS));
  const visit = goesOn ? was.visit : { from: stored(), start: now };

  if (!there || !sight.atEnd) {
    const mark = was.look !== null && end - was.look.since >= LOOK_MIN_MS ? { at: end, turn: was.look.turn } : null;
    return { presence: { visit, away, look: null }, mark, wake: there ? idleAt : null };
  }

  const since = was.look?.since ?? now;
  const left = was.look?.left ?? null;
  const { turn } = sight;
  let due: number | null = null;
  if (left === null) due = since + LOOK_MIN_MS;
  else if (left.turn !== turn) due = left.at + MARK_EVERY_MS;
  const mark = due !== null && now >= due ? { at: now, turn } : null;
  return {
    presence: { visit, away, look: { since, turn, left: mark ?? left } },
    mark,
    wake: due === null || mark !== null ? idleAt : Math.min(due, idleAt),
  };
}
