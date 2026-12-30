// CONV3 — what the rail's find searched, said plainly, and (server lane) the hit
// list. Text nodes only. Two lanes: with every turn held, the find runs client-side
// over the loaded excerpts and the caption says so; with turns not loaded it asks
// the server (`conv_q`, full scrubbed prompt/answer/ask text of EVERY turn) and
// lists the matching turn ids with bounded excerpts. Never a silent partial: a
// pending or failed server search is named, and the failure falls back to the
// loaded excerpts with that said too.

import { useEffect, useRef, type ReactElement } from "react";
import type { ConvOrder } from "./convOrder";
import type { FindHit } from "./convSearch";

export interface FindCaption {
  lane: "client" | "server" | "pending" | "error" | "short";
  loaded: number;
  total: number;
  /** Server lane: matches counted (server total plus note-only hits). */
  matches: number;
  /** Server lane: how many hits are listed when the server capped its list; null when not capped. */
  showing: number | null;
  /** Which of them a capped list holds. */
  end: ConvOrder;
  promptOnly: boolean;
}

/** The caption text of each lane (exported so the tests pin the exact words). */
export function findCaptionText(c: FindCaption): string {
  switch (c.lane) {
    case "client":
      return `Searched all ${c.loaded} loaded turns (excerpts)`;
    case "short":
      return `Searched ${c.loaded} of ${c.total} loaded turns (excerpts). Type 2 or more characters to search the whole session.`;
    case "pending":
      return `Searching all ${c.total} turns on the server…`;
    case "error":
      return `Could not search the whole session on the server. Showing matches in the ${c.loaded} loaded turns only (excerpts).`;
    case "server": {
      const what = c.promptOnly ? "prompt text only" : "full prompt and answer text";
      const k = `${c.matches} match${c.matches === 1 ? "" : "es"}`;
      const cap = c.showing === null ? "" : ` (showing the ${c.end} ${c.showing})`;
      return `Searched all ${c.total} turns on the server (${what}): ${k}${cap}`;
    }
  }
}

const FIELD_LABEL: Record<FindHit["field"], string> = {
  prompt: "Prompt",
  answer: "Answer",
  ask: "Question",
  note: "Your note",
};

export function ConvFindCaption({ caption }: { caption: FindCaption }): ReactElement {
  const isNote = caption.lane === "pending" || caption.lane === "error";
  return (
    <p
      className={caption.lane === "error" ? "kb-convrail__hint kb-convrail__hint--warn" : "kb-convrail__hint"}
      data-testid={isNote ? "conv-find-note" : "conv-find-caption"}
      data-lane={caption.lane}
      role="status"
    >
      {findCaptionText(caption)}
    </p>
  );
}

export function ConvFindResults({
  hits,
  current,
  hrefForId,
  isShown,
  onShow,
}: {
  hits: readonly FindHit[];
  current: string | null;
  hrefForId: (id: string) => string | null;
  /** True when the turn is held AND in the list as filtered, so "Show in list" can land on it. */
  isShown: (id: string) => boolean;
  onShow: (id: string) => void;
}): ReactElement | null {
  const curRef = useRef<HTMLLIElement | null>(null);
  useEffect(() => {
    curRef.current?.scrollIntoView?.({ block: "nearest" });
  }, [current]);
  if (hits.length === 0) return null;
  return (
    <ul className="kb-convrail__hits" data-testid="conv-find-results" role="list" aria-label="Matching turns">
      {hits.map((h) => {
        const href = hrefForId(h.id);
        const cur = h.id === current;
        return (
          <li
            key={h.id}
            ref={cur ? curRef : undefined}
            className="kb-convrail__hit"
            data-testid="conv-find-hit"
            data-turn={h.id}
            data-field={h.field}
            aria-current={cur ? "true" : undefined}
          >
            <div className="kb-convrail__hithead">
              <span className="kb-convrail__n">{h.n === null ? "Turn not loaded" : `#${h.n}`}</span>
              <span className="kb-convrail__chip">{FIELD_LABEL[h.field]}</span>
              {h.leftBehind ? <span className="kb-convrail__chip">left behind</span> : null}
              <span className="kb-convrail__tools">
                {href ? (
                  <a
                    className="kb-convrail__btn"
                    data-testid="conv-find-open"
                    href={href}
                    target="_blank"
                    rel="noreferrer"
                    aria-label={h.n === null ? "Open the matching turn in the session reader" : `Open turn ${h.n} in the session reader`}
                  >
                    Open turn
                  </a>
                ) : null}
                {isShown(h.id) ? (
                  <button
                    type="button"
                    className="kb-convrail__btn"
                    data-testid="conv-find-show"
                    aria-label={h.n === null ? "Show the matching turn in the list" : `Show turn ${h.n} in the list`}
                    onClick={() => onShow(h.id)}
                  >
                    Show in list
                  </button>
                ) : null}
              </span>
            </div>
            <p className="kb-convrail__hittext">{h.excerpt}</p>
          </li>
        );
      })}
    </ul>
  );
}
