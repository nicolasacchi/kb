// LIVEWORDS - the message the agent is writing now, drawn as the last turn of the list and marked as
// unfinished. It is made of what the daemon's tail answer carries beside the turns (`TailWriting`) and goes
// when the finished message is there, in the same place and with the same look, so nothing moves.
//
// It is no turn: no id, no copy, no fold, no Run, no figure, and Find does not look in it. Nothing in it moves
// by itself, so there is nothing to stop for reduced motion. The list's log has its announcements off: a
// screen reader reads it when its user goes there, not every second.

import { memo, useEffect, useState, type ReactElement } from "react";
import type { TailWriting } from "../../api/convTail";
import { isOpen, type KindStates } from "./convKinds";
import type { LinkCtx } from "./convLinks";
import { ConvMarkdown } from "./ConvMarkdown";
import { ConvRunContext } from "./ConvRun";
import { ConvGrowingContext } from "./tailContext";
import { liveNowText, UNFINISHED, WRITING_CUT, type LiveNow } from "./tailText";

interface Props {
  /** Keeps its identity while the text is the same. */
  blocks: TailWriting["blocks"];
  cut: boolean;
  states: KindStates;
  linkCtx: LinkCtx;
}

export const ConvWriting = memo(function ConvWriting({ blocks, cut, states, linkCtx }: Props): ReactElement {
  return (
    <ConvGrowingContext.Provider value>
    <ConvRunContext.Provider value={null}>
      <div className="kb-convview__block kb-convview__writing" data-testid="convview-writing">
        <div className="kb-convview__turn kb-convview__turn--assistant">
          <div className="kb-convview__turnhead kb-convview__turnhead--prov">
            <span className="kb-convview__prov" data-testid="convview-writing-mark">
              {UNFINISHED}
            </span>
          </div>
          {blocks.map((b, i) => {
            const kind = b.kind === "thinking" ? "thinking" : "claude";
            // A kind the reader folds shows its size only, as its finished line will.
            if (!isOpen(kind, states)) {
              return (
                <p key={i} className="kb-convview__writingfold" data-kb-kind={kind} data-testid="convview-writing-folded">
                  {`${kind === "thinking" ? "Thinking" : "Answer"}, ${b.text.length.toLocaleString("en-US")} characters`}
                </p>
              );
            }
            return (
              <div
                key={i}
                className={`kb-convview__item kb-convview__item--md${kind === "thinking" ? " kb-convview__item--thinking" : ""}`}
                data-kb-kind={kind}
                data-testid="convview-writing-item"
              >
                <ConvMarkdown text={b.text} ctx={linkCtx} hitKey={`writing:${i}`} />
              </div>
            );
          })}
          {cut ? (
            <p className="kb-convview__writingfold" data-testid="convview-writing-cut">
              {WRITING_CUT}
            </p>
          ) : null}
        </div>
      </div>
    </ConvRunContext.Provider>
    </ConvGrowingContext.Provider>
  );
});

/** "Writing for 24 s" with a clock of its own: the view is not rendered every second for it. */
export function LiveNowClock({ now, receivedAt }: { now: LiveNow; receivedAt: number }): ReactElement {
  const [ms, setMs] = useState(() => Date.now());
  useEffect(() => {
    setMs(Date.now());
    const h = window.setInterval(() => setMs(Date.now()), 1_000);
    return () => window.clearInterval(h);
  }, [receivedAt]);
  return <>{liveNowText(now, receivedAt, ms)}</>;
}
