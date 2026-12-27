// The reading part of a card: the operator's last prompt in one line, the agent's last answer in full, drawn by the
// Conversation view's own Markdown component in that view's colours, the files the exchange changed and what it left
// to see (`ToSee.tsx`). A long answer is folded; "Show all" opens it. Nothing is read before the card comes near the
// screen (`onNear`) and the page gives it its turn (`load`).

import { memo, useEffect, useLayoutEffect, useMemo, useRef, useState, type CSSProperties, type ReactElement, type ReactNode, type RefObject } from "react";
import { Link } from "react-router-dom";
import type { LiveStatusRow } from "../../api/generated/LiveStatusRow";
import { relativeAge } from "../../lib/time";
import { ConvPhoneContext } from "../convview/ConvIcon";
import { ConvMarkdown } from "../convview/ConvMarkdown";
import { EMPTY_CTX, type LinkCtx } from "../convview/convLinks";
import { AnswerPoints, type AnswerPointsProps } from "../points/AnswerPoints";
import { sessionPageHref } from "../rail/changes/changesModel";
import { scrollerOf } from "./keepPlace";
import { useLastAnswer, type LastAnswer } from "./lastAnswer";
import { ToSee } from "./ToSee";
import "../convview/convview.css";
import "../convview/convphone.css";

/** A longer answer is folded to FOLD_PX; one that is only a little longer is not worth a press. */
export const FOLD_PX = 480;
export const FOLD_FROM_PX = 640;
/** So many file names; the rest is a number. */
export const FILES_SHOWN = 6;

const baseName = (path: string): string => path.slice(path.lastIndexOf("/") + 1) || path;

/** Where the text is from, when that is not simply the capture of this very turn. */
export function sourceNote(a: Pick<LastAnswer, "source" | "captured">, now: number): string | null {
  if (a.source === "terminal") return "Read from the terminal. This turn is not captured yet.";
  if (a.source === "capture") return null;
  const age = a.captured === null ? "" : relativeAge(a.captured, now);
  const when = age === "" ? "" : age === "now" ? " from just now" : ` from ${age} ago`;
  return `This is the last capture${when}. It is older than the end of the turn, so newer text may be missing. Open the terminal to read it.`;
}

/** Once: the card is on the screen or within one screen of it. At once where a browser cannot say. */
function useNear(onNear: () => void): RefObject<HTMLDivElement | null> {
  const box = useRef<HTMLDivElement>(null);
  const say = useRef(onNear);
  say.current = onNear;
  useEffect(() => {
    const el = box.current;
    if (el === null) return;
    if (typeof IntersectionObserver === "undefined") {
      say.current();
      return;
    }
    const io = new IntersectionObserver(
      (entries) => {
        if (!entries.some((e) => e.isIntersecting)) return;
        io.disconnect();
        say.current();
      },
      // The box that scrolls is the root: a margin counts only there.
      { root: scrollerOf(el), rootMargin: "100% 0px" },
    );
    io.observe(el);
    return () => io.disconnect();
  }, []);
  return box;
}

function Folded({ name, onFold, children }: { name: string; onFold: (at: Element) => void; children: ReactNode }): ReactElement {
  const outer = useRef<HTMLDivElement>(null);
  const inner = useRef<HTMLDivElement>(null);
  const [long, setLong] = useState(false);
  const [all, setAll] = useState(false);
  useLayoutEffect(() => {
    const el = inner.current;
    if (el === null) return;
    const read = (): void => setLong(el.offsetHeight > FOLD_FROM_PX);
    read();
    if (typeof ResizeObserver === "undefined") return;
    const ro = new ResizeObserver(read);
    ro.observe(el);
    return () => ro.disconnect();
  }, []);
  // Folded again from far down: the reader goes back to the top of this card, not to somewhere below it.
  const was = useRef(all);
  useLayoutEffect(() => {
    if (was.current && !all && outer.current !== null) onFold(outer.current);
    was.current = all;
  }, [all, onFold]);
  const folded = long && !all;
  return (
    <>
      <div
        ref={outer}
        className="kb-review__fold"
        data-testid="review-text"
        data-folded={folded ? "" : undefined}
        style={folded ? { maxHeight: FOLD_PX } : undefined}
        // The keyboard went to a link under the fold: it must be seen.
        onFocus={(e) => {
          if (folded && e.target.getBoundingClientRect().bottom > e.currentTarget.getBoundingClientRect().bottom - 1) setAll(true);
        }}
      >
        <div ref={inner}>{children}</div>
      </div>
      {long ? (
        <button
          type="button"
          className="kb-review__btn"
          data-testid="review-all"
          aria-expanded={all}
          aria-label={`${all ? "Show less" : "Show all"} of the answer of ${name}`}
          onClick={() => setAll(!all)}
        >
          {all ? "Show less" : "Show all"}
        </button>
      ) : null}
    </>
  );
}

function Files({ sid, files, partial }: { sid: string; files: readonly string[]; partial: boolean }): ReactElement | null {
  if (files.length === 0) return null;
  const rest = files.length - FILES_SHOWN;
  return (
    <p className="kb-review__files" data-testid="review-files">
      <span>
        {`${partial ? "At least " : ""}${files.length} ${files.length === 1 ? "file" : "files"} changed: `}
      </span>
      {files.slice(0, FILES_SHOWN).map((path, i) => (
        <span key={path}>
          {i > 0 ? ", " : ""}
          <span className="kb-review__file" title={path} dir="auto">
            {baseName(path)}
          </span>
        </span>
      ))}
      {rest > 0 ? ` and ${rest} more` : ""}
      {". "}
      <Link to={sessionPageHref(sid)} data-testid="review-changes">
        All changes of the session
      </Link>
    </p>
  );
}

export interface ReviewAnswerProps {
  itemKey: string;
  termId: string;
  sid: string;
  harness: string;
  /** The terminal's folder. */
  cwd: string;
  live: LiveStatusRow | null;
  finished: number;
  /** The terminal's name. */
  name: string;
  now: number;
  phone: boolean;
  load: boolean;
  /** The Conversation view's colours, face and size. */
  look: CSSProperties;
  onNear: (key: string) => void;
  /** The text is there, or it is known that there is none. `turn`: the newest turn it shows. */
  onRead: (key: string, turn: string | null) => void;
  onFold: (at: Element) => void;
  /** Put this into the reply. */
  onWrite: (text: string) => void;
  onKeep?: AnswerPointsProps["onKeep"];
}

export const ReviewAnswer = memo(function ReviewAnswer(p: ReviewAnswerProps): ReactElement {
  const { itemKey, sid, onRead, onNear } = p;
  const a = useLastAnswer({ termId: p.termId, sid, live: p.live, finished: p.finished, load: p.load });
  const box = useNear(() => onNear(itemKey));
  const settled = a.state !== "loading";
  useEffect(() => {
    if (settled) onRead(itemKey, a.newest);
  }, [settled, itemKey, a.newest, onRead]);
  const ctx = useMemo<LinkCtx>(() => ({ ...EMPTY_CTX, sid }), [sid]);
  const note = a.state === "ready" && a.text !== null ? sourceNote(a, p.now) : null;

  let body: ReactElement;
  if (a.state === "loading") {
    body = (
      <p className="kb-review__quiet kb-review__quiet--wait" data-testid="review-loading">
        Loading the answer
      </p>
    );
  } else if (a.state === "failed") {
    body = (
      <p className="kb-review__quiet" role="alert" data-testid="review-failed">
        The answer could not be read.{" "}
        <button type="button" className="kb-review__btn" data-testid="review-retry" onClick={a.retry}>
          Try again
        </button>
      </p>
    );
  } else if (a.text === null) {
    body = (
      <p className="kb-review__quiet" data-testid="review-notext">
        The agent wrote no text in this turn. Open the terminal to see what it did.
      </p>
    );
  } else {
    body = (
      <Folded name={p.name} onFold={p.onFold}>
        <div className="kb-convview kb-review__text" data-phone={p.phone ? "" : undefined} style={p.look}>
          <ConvMarkdown text={a.text} ctx={ctx} hitKey={`review:${itemKey}`} />
        </div>
      </Folded>
    );
  }
  return (
    <ConvPhoneContext.Provider value={p.phone}>
      <div className="kb-review__answer" ref={box} aria-busy={a.state === "loading"} data-testid="review-answer" data-source={a.state === "ready" ? a.source : undefined}>
        {a.prompt !== null ? (
          <p className="kb-review__prompt" data-testid="review-prompt">
            <span className="kb-review__you">You: </span>
            <span dir="auto">{a.prompt.replace(/\s+/g, " ").trim()}</span>
          </p>
        ) : null}
        {note !== null ? (
          <p className="kb-review__note" data-testid="review-source">
            {note}
          </p>
        ) : null}
        {body}
        {a.state === "ready" && a.text !== null ? <AnswerPoints answer={a.text} onWrite={p.onWrite} onKeep={p.onKeep} /> : null}
        {a.state === "ready" ? <Files sid={sid} files={a.files} partial={a.partial} /> : null}
        <ToSee termId={p.termId} sid={sid} harness={p.harness} cwd={p.cwd} finished={p.finished} name={p.name} phone={p.phone} look={p.look} load={p.load} turns={a.state === "ready" ? a.answers : null} />
      </div>
    </ConvPhoneContext.Provider>
  );
});
