// To review: every terminal whose agent finished a turn since the operator last looked, one card under the other,
// the oldest first, each to be read and answered on the spot. The rows are the hub's own join (`useSwitchRows`),
// the list is its own rule (`reviewModel.ts`), and "Seen" leaves the mark a look at the terminal leaves
// (`looked.ts`), so the hub says the same. A terminal that asks something is answered on the Terminals page: here
// one line leads there.
//
// It must not import the engine or `@xterm/*` (`no-static-xterm.test.ts`).

import { useCallback, useLayoutEffect, useMemo, useRef, useState, type CSSProperties, type ReactElement } from "react";
import { Link } from "react-router-dom";
import { useQueryClient } from "@tanstack/react-query";
import { Icon } from "@kb/ui/icons";
import { StateCard } from "@kb/ui/StateCard";
import { useDocumentTitle } from "../../hooks/useDocumentTitle";
import { useIsMobile } from "../../hooks/useIsMobile";
import { LIVE_SESSIONS_KEY, useLiveSessions } from "../../hooks/useLiveSessions";
import { useNowTick } from "../../hooks/useNowTick";
import { dismissToast, toast } from "../../lib/toast";
import { useConvTheme } from "../convview/convTheme";
import { useConvViewPrefs } from "../convview/convViewPrefs";
import { readerFont } from "../convview/readerFont";
import { TERM_FONT_FAMILY } from "../fonts";
import { RunBadge } from "../hub/RunBadge";
import { buildHubUrl, FROM_HUB_STATE, type HubRow } from "../hub/termHub";
import { useSwitchRows } from "../hub/useSwitchRows";
import { readMark, restoreMark, useLookedMarks, writeMark } from "../looked";
import { readFont } from "../phone/fontSteps";
import { WhenDoneNotSent } from "../prompts/WhenDoneBar";
import { useTermFont } from "../termFont";
import { useTerms } from "../useTerms";
import { useKeepPlace } from "./keepPlace";
import { ReviewCard } from "./ReviewCard";
import { byFinish, neverLooked, stillWorking, type ReviewItem } from "./reviewModel";
import { useToReview } from "./useToReview";
import "./review.css";

/** So many cards read their text at the same time. */
export const AT_ONCE = 3;

const NONE: ReadonlySet<string> = new Set();

/**
 * The operator has read these. Returns what takes that back; a terminal that was really looked at since keeps the
 * later look. Null when this browser keeps nothing.
 */
export function markSeen(items: readonly ReviewItem[], turnOf: (key: string) => string | null): (() => void) | null {
  const done = items.map(({ key, sid, finished }) => {
    const was = readMark(sid);
    // Never before the end of the turn, whatever this device's clock says: the card would stay.
    const at = Math.max(Date.now(), finished * 1000);
    writeMark(sid, { at, turn: turnOf(key) });
    return { sid, was, at };
  });
  if (done.some((d) => readMark(d.sid)?.at !== d.at)) return null;
  return () => {
    for (const d of done) if (readMark(d.sid)?.at === d.at) restoreMark(d.sid, d.was);
  };
}

/** The list, with the card that has the keyboard kept in it while its terminal is there. */
function useCards(rows: readonly HubRow[], here: string | null): ReviewItem[] {
  const listed = useToReview(rows);
  const last = useRef<readonly ReviewItem[]>([]);
  const cards = useMemo(() => {
    if (here === null || listed.some((i) => i.row.term.id === here)) return listed;
    const was = last.current.find((i) => i.row.term.id === here);
    const row = rows.find((r) => r.term.id === here);
    if (was === undefined || row === undefined || row.run === "ended" || row.term.session_id !== was.sid) return listed;
    return [...listed, { ...was, row }].sort(byFinish);
  }, [listed, rows, here]);
  useLayoutEffect(() => {
    last.current = cards;
  }, [cards]);
  return cards;
}

function Working({ rows, now }: { rows: readonly HubRow[]; now: number }): ReactElement | null {
  if (rows.length === 0) return null;
  return (
    <section className="kb-review__working" data-testid="review-working" aria-labelledby="kb-review-working">
      <h2 className="kb-review__sub" id="kb-review-working">
        Still working
      </h2>
      <ul className="kb-review__list">
        {rows.map((r) => (
          <li key={r.term.id} data-term={r.term.id}>
            <Link className="kb-review__worker" to={buildHubUrl({ id: r.term.id })} state={FROM_HUB_STATE}>
              <span className="kb-review__workername" dir="auto">
                {r.title}
              </span>
              <RunBadge run={r.run} since={r.activity.since} now={now} />
            </Link>
          </li>
        ))}
      </ul>
    </section>
  );
}

export function ReviewPage(): ReactElement {
  useDocumentTitle("To review");
  const qc = useQueryClient();
  const now = useNowTick();
  const phone = useIsMobile();
  const terms = useTerms();
  const live = useLiveSessions();
  const rows = useSwitchRows();
  const looks = useLookedMarks();

  const page = useRef<HTMLElement>(null);
  const heading = useRef<HTMLHeadingElement>(null);
  const showTop = useKeepPlace(page);

  // The card with the keyboard in it.
  const [here, setHere] = useState<string | null>(null);
  const cards = useCards(rows, here);
  // A reply is answered seconds after it was sent: what the page shows by then counts.
  const latest = useRef({ cards, here });
  latest.current = { cards, here };
  const onKeyboard = useCallback((id: string, on: boolean): void => setHere((cur) => (on ? id : cur === id ? null : cur)), []);

  // Which cards may read their text: those near the screen, the first ones first, AT_ONCE at a time.
  const [near, setNear] = useState(NONE);
  const [read, setRead] = useState(NONE);
  const turns = useRef(new Map<string, string | null>());
  const onNear = useCallback((key: string): void => setNear((s) => (s.has(key) ? s : new Set(s).add(key))), []);
  const onRead = useCallback((key: string, turn: string | null): void => {
    turns.current.set(key, turn);
    setRead((s) => (s.has(key) ? s : new Set(s).add(key)));
  }, []);
  const started = useRef(NONE);
  const load = useMemo(() => {
    const on = new Set<string>();
    let free = AT_ONCE;
    const wanted: string[] = [];
    for (const { key } of cards) {
      if (read.has(key)) on.add(key);
      else if (started.current.has(key)) {
        on.add(key);
        free -= 1;
      } else if (near.has(key)) wanted.push(key);
    }
    for (const key of wanted.slice(0, Math.max(0, free))) on.add(key);
    return on;
  }, [cards, near, read]);
  useLayoutEffect(() => {
    started.current = load;
  }, [load]);

  const stored = useConvViewPrefs();
  const desktopFont = useTermFont();
  const [phoneFont] = useState(readFont);
  const theme = useConvTheme(page);
  const { px } = readerFont(stored.font, phone ? phoneFont : desktopFont);
  const look = useMemo<CSSProperties>(
    () => ({ ...theme, fontFamily: TERM_FONT_FAMILY, ...(px !== null ? ({ "--kbcv-font-size": `${px}px` } as CSSProperties) : {}) }),
    [theme, px],
  );

  // One Undo at a time: the last thing that was marked.
  const undoToast = useRef<number | null>(null);
  const mark = (items: readonly ReviewItem[]): (() => void) | null => {
    const undo = markSeen(items, (key) => turns.current.get(key) ?? null);
    if (undo === null) toast.err("This browser keeps nothing, so it cannot remember what you have seen.");
    return undo;
  };
  const offerUndo = (undo: () => void, n: number): void => {
    if (undoToast.current !== null) dismissToast(undoToast.current);
    undoToast.current = toast.ok(n === 1 ? "Marked as seen" : `Marked ${n} as seen`, { label: "Undo", onClick: undo });
  };

  const cardOf = (id: string): HTMLElement | null => page.current?.querySelector<HTMLElement>(`[data-review-card="${id}"]`) ?? null;
  /** The card to read when the one before it has left. */
  const next = useRef<string | null>(null);
  const onSeen = (item: ReviewItem, replied: boolean): void => {
    const { id } = item.row.term;
    const shown = latest.current.cards;
    const at = shown.findIndex((c) => c.row.term.id === id);
    const after = shown[at + 1] ?? shown.find((c) => c.row.term.id !== id);
    const nextId = after?.row.term.id ?? null;
    // The keyboard goes on while this card is still there: a phone would put its keyboard away in between.
    if (latest.current.here === id) {
      const to = nextId === null ? heading.current : cardOf(nextId)?.querySelector<HTMLElement>(replied ? "textarea" : "[data-review-seen]");
      to?.focus({ preventScroll: true });
    }
    next.current = nextId;
    const undo = mark([item]);
    if (undo === null) next.current = null;
    else if (!replied) offerUndo(undo, 1);
  };
  useLayoutEffect(() => {
    const id = next.current;
    if (id === null) return;
    next.current = null;
    showTop(cardOf(id));
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [cards]);

  const allSeen = (): void => {
    const undo = mark(cards);
    if (undo === null) return;
    heading.current?.focus({ preventScroll: true });
    offerUndo(undo, cards.length);
  };
  const onFold = useCallback((el: Element): void => showTop(el.closest("[data-review-card]")), [showTop]);

  const asking = rows.filter((r) => r.tier === "needs").length;
  const unknown = neverLooked(rows, looks, cards);

  let state: ReactElement | null = null;
  if (terms.isLoading || (live.loading && terms.terms.length > 0)) state = <StateCard kind="loading" title="Loading what finished" />;
  else if ((terms.isError && terms.terms.length === 0) || (live.error && live.rows.length === 0)) {
    state = (
      <div data-testid="review-error">
        <StateCard
          kind="degraded"
          title="Cannot read what finished"
          reason="The daemon did not answer."
          actions={[
            {
              label: "Retry",
              key: "retry",
              onClick: () => {
                void qc.invalidateQueries({ queryKey: ["terms"] });
                void qc.invalidateQueries({ queryKey: LIVE_SESSIONS_KEY });
              },
            },
          ]}
        />
      </div>
    );
  }

  return (
    <section className={`kb-review${phone ? " kb-review--phone" : ""}`} data-testid="review-page" ref={page}>
      <header className="kb-review__top">
        <h1 className="kb-review__title" ref={heading} tabIndex={-1}>
          To review
        </h1>
        <span className="kb-review__count" role="status" data-testid="review-count">
          {state !== null || cards.length === 0 ? "" : cards.length === 1 ? "1 terminal" : `${cards.length} terminals`}
        </span>
        <Link className="kb-review__btn kb-review__btn--end" to={buildHubUrl()} data-testid="review-hub">
          Terminals
        </Link>
        {state === null && cards.length > 0 ? (
          <button type="button" className="kb-review__btn" data-testid="review-all-seen" onClick={allSeen}>
            Mark all as seen
          </button>
        ) : null}
      </header>
      <WhenDoneNotSent />
      {state}
      {state === null && asking > 0 ? (
        <Link className="kb-review__asks" to={buildHubUrl({ filter: { needs: true } })} data-testid="review-asks">
          <Icon.Warn aria-hidden="true" width={16} height={16} />
          {asking === 1 ? "1 terminal asks you something" : `${asking} terminals ask you something`}
        </Link>
      ) : null}
      {state === null
        ? cards.map((item) => (
            <ReviewCard
              key={item.row.term.id}
              item={item}
              look={look}
              now={now}
              phone={phone}
              load={load.has(item.key)}
              onNear={onNear}
              onRead={onRead}
              onFold={onFold}
              onSeen={onSeen}
              onKeyboard={onKeyboard}
            />
          ))
        : null}
      {state === null && cards.length === 0 ? (
        <>
          <p className="kb-review__empty" data-testid="review-empty">
            Nothing to review. No agent has finished a turn since you last looked.
          </p>
          {unknown > 0 ? (
            <p className="kb-review__note" data-testid="review-unknown">
              {unknown === 1 ? "1 finished terminal was" : `${unknown} finished terminals were`} never opened in this browser, so it does not know what you have seen there.
            </p>
          ) : null}
          <Working rows={stillWorking(rows)} now={now} />
        </>
      ) : null}
    </section>
  );
}
