// TERMUI — the peek card: what another terminal is doing, without opening it.
// Name, run state, activity line, a few facts, then the live tail of its
// screen. The screen text is terminal bytes: it comes from peekStore (never a
// TanStack Query cache) and is rendered as ONE React text node inside <pre>.
// A mounted card owns at most ONE refresh interval (none for a pane that has
// ended or is not answering); an unmounted card asks nothing.
// The card is hoverable (the pointer may rest on it, and holds it open) and a
// click on it opens the terminal, but it never takes the focus: the keyboard
// way to the terminal is the trigger itself. The card of a terminal that asks
// has its answer keys (`answer/TermAnswer.tsx`), for the pointer alone, under the
// prompt they answer in place of the screen; it is a group then, a tooltip holds
// no button.

import {
  Fragment,
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  type MouseEvent,
  type ReactElement,
} from "react";
import { useNowTick } from "../../hooks/useNowTick";
import { humanizeDuration } from "../../lib/time";
import { TermAnswer } from "../answer/TermAnswer";
import { Meter, toneForContext } from "../charts";
import { RunBadge } from "../hub/RunBadge";
import type { HubRow } from "../hub/termHub";
import { loadFacts } from "../pause/loadModel";
import { useHostLoad } from "../pause/usePause";
import { holdPeek, releasePeek, type PeekRect, type PeekSide } from "./peekControl";
import { placePeek, type PeekBox } from "./peekPlace";
import { loadPeek, peekCached, type PeekEntry } from "./peekStore";
import "./peek.css";

/** How often a showing card re-reads the screen. */
export const PEEK_REFRESH_MS = 2000;
/** The card's id: its trigger points here with `aria-details` while the card shows (there is only ever one). */
export const PEEK_CARD_ID = "kb-term-peek";

/** A press on the card moves no focus (the terminal being typed in keeps it) and starts no text selection. */
const keepFocus = (e: MouseEvent): void => e.preventDefault();

interface Shot {
  /** Null until the first read of this terminal answers. */
  entry: PeekEntry | null;
  /** Epoch ms `entry` was handed to the card. */
  seenAt: number;
  /** `entry` was read after the pane ended; a tail cached or read before that is not the final one. */
  final: boolean;
}

const UNMEASURED: PeekBox = { width: 0, height: 0 };

export interface TermPeekCardProps {
  /** Mount one card per terminal (`key` it by the terminal id): the screen state is per instance. */
  row: HubRow;
  rect: PeekRect;
  side: PeekSide;
  /** A click on the card: open this terminal. */
  onOpen: () => void;
}

export function TermPeekCard({ row, rect, side, onOpen }: TermPeekCardProps): ReactElement {
  const id = row.term.id;
  const stale = row.term.stale;
  const ended = row.run === "ended";
  const now = useNowTick(10_000);
  const [answering, setAnswering] = useState(false);
  const [shot, setShot] = useState<Shot>(() => ({ entry: peekCached(id), seenAt: Date.now(), final: false }));

  // A terminal that is not answering is not read at all.
  useEffect(() => {
    if (stale) return;
    let showing = true;
    const pull = (force: boolean): void => {
      void loadPeek(id, { force }).then((entry) => {
        if (showing) setShot({ entry, seenAt: Date.now(), final: ended });
      });
    };
    // A live tail read moments ago (moving back and forth along a list) is
    // reused. A dead pane's screen cannot change any more: it is read once,
    // afresh (a cached tail may predate the exit), and never refreshed.
    pull(ended);
    const timer = ended
      ? undefined
      : window.setInterval(() => {
          if (!document.hidden) pull(true);
        }, PEEK_REFRESH_MS);
    return () => {
      showing = false;
      window.clearInterval(timer);
    };
  }, [id, stale, ended]);

  // Measured before paint on every render: the card grows when the screen
  // arrives. What is measured is the size the card WANTS, with the placement's
  // caps lifted for the reading, so a capped card is never taken for one that
  // fits (it would be let grow again, and flicker).
  const ref = useRef<HTMLDivElement>(null);
  const [box, setBox] = useState<PeekBox>(UNMEASURED);
  useLayoutEffect(() => {
    const el = ref.current;
    if (el === null) return;
    const { maxWidth, maxHeight } = el.style;
    el.style.maxWidth = "none";
    const width = el.offsetWidth;
    el.style.maxWidth = maxWidth;
    // The height it wants at the width it really has.
    el.style.maxHeight = "none";
    const height = el.offsetHeight;
    el.style.maxHeight = maxHeight;
    if (width !== box.width || height !== box.height) setBox({ width, height });
  });
  const pos = placePeek(rect, side, box, { width: window.innerWidth, height: window.innerHeight });

  const entry = stale ? null : shot.entry;
  const screen = useMemo(() => (entry !== null && entry.lines.length > 0 ? entry.lines.join("\n") : null), [entry]);
  let note: string | null = null;
  let foot: string | null = null;
  if (stale && row.term.ended !== undefined) {
    // A terminal that ended is stale on the wire too: it is over, not out of reach.
    foot = "Its screen is not kept";
  } else if (stale) {
    // The card's own lines already say it is not answering (the activity line, or the project it
    // is filed under): the foot says what that means for this card.
    foot = "Its screen cannot be read";
  } else if (entry === null) {
    note = "Reading the screen…";
  } else if (screen === null) {
    note = entry.error !== null ? "Screen unavailable" : "The screen is empty";
  }
  if (entry !== null && ended && shot.final && entry.error === null) {
    foot = "Final screen";
  } else if (entry !== null && (screen !== null || entry.error === null)) {
    // The newer of the two clocks: the 10 s tick, and the moment this tail arrived.
    const ageMs = Math.max(now, shot.seenAt) - entry.at;
    foot = `Screen as of ${ageMs < 2000 ? "just now" : `${humanizeDuration(ageMs)} ago`}`;
    if (entry.error !== null) foot += ". The last read failed";
  }

  const a = row.activity;
  const pct = a.contextPct === null ? null : Math.round(Math.max(0, Math.min(100, a.contextPct)));
  // One line of text. The cost leads, so an ellipsis at the end never hides it.
  const facts = [
    a.costUsd === null ? "" : `$${a.costUsd.toFixed(2)}`,
    row.term.harness,
    row.project,
    a.model ?? "",
    a.branch ?? "",
  ].filter((f) => f !== "");
  const load = useHostLoad(now);
  const uses = stale || ended ? null : loadFacts(load, id);
  return (
    <div
      ref={ref}
      id={PEEK_CARD_ID}
      role={answering ? "group" : "tooltip"}
      aria-label={answering ? `Preview of ${row.title}` : undefined}
      className="kb-termpeek"
      data-testid="term-peek"
      data-term={id}
      style={{ left: pos.left, top: pos.top, maxWidth: pos.maxWidth, maxHeight: pos.maxHeight }}
      onPointerEnter={holdPeek}
      onPointerLeave={releasePeek}
      onMouseDown={keepFocus}
      onClick={onOpen}
    >
      <div className="kb-termpeek__head">
        <span className="kb-termpeek__title" dir="auto">
          {row.title}
        </span>
        <RunBadge run={row.run} since={a.since} now={now} />
      </div>
      {a.headline !== "" && (
        <p className="kb-termpeek__headline" data-testid="term-peek-headline" dir="auto">
          {a.headline}
        </p>
      )}
      {facts.length > 0 && (
        <p className="kb-termpeek__facts" data-testid="term-peek-facts">
          {/* Each fact is isolated: a right-to-left name cannot reorder its neighbours or the separators. */}
          {facts.map((fact, i) => (
            <Fragment key={i}>
              {i > 0 && " \u00b7 "}
              <bdi>{fact}</bdi>
            </Fragment>
          ))}
        </p>
      )}
      {uses !== null && (
        <p className="kb-termpeek__facts kb-termpeek__load" data-testid="term-peek-load">
          {uses}
        </p>
      )}
      {pct !== null && (
        <div className="kb-termpeek__ctx" data-testid="term-peek-context">
          <Meter value={pct} label={`Context ${pct}%`} tone={toneForContext(pct)} className="kb-termpeek__meter" />
          {/* The meter's label already says it to assistive tech. */}
          <span aria-hidden="true">{`Context ${pct}%`}</span>
        </div>
      )}
      {screen !== null && !answering && (
        <pre className="kb-peek__screen" data-testid="term-peek-screen">
          {screen}
        </pre>
      )}
      {note !== null && !answering && (
        <p className="kb-termpeek__note" data-testid="term-peek-note">
          {note}
        </p>
      )}
      {foot !== null && !answering && (
        <p className="kb-termpeek__foot" data-testid="term-peek-foot">
          {foot}
        </p>
      )}
      <TermAnswer row={row} place="card" onShown={setAnswering} />
    </div>
  );
}
