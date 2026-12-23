// What the reader's bar says about the terminal while the reader covers the whole window and the panel's
// own title bar is out of sight: its run state (mark and word) and its name, read the way that bar reads
// them, so the two never disagree.

import type { ReactElement } from "react";
import { StateMark } from "@kb/ui/StateMark";
import { RunBadge } from "../hub/RunBadge";
import type { RunState } from "../hub/runState";
import { markFor } from "../phone/PhoneTitleBar";
import { phaseWord, stateWord } from "../TermHeader";
import { useTermTitle } from "../useTermTitle";

export interface ReaderHeadProps {
  termId: string;
  harness: string;
  /** The stream's phase, as the panel has it. */
  phase: string;
  needsYou: boolean;
  working: boolean;
}

export function ReaderHead({ termId, harness, phase, needsYou, working }: ReaderHeadProps): ReactElement {
  const named = useTermTitle(termId);
  const mark = markFor(phase, needsYou, working, named?.run ?? null);
  const name = named?.title ?? harness;
  return (
    <div className="kb-convview__head" data-testid="convview-head">
      {stateWord(phase, mark) !== null ? (
        // A mark with a word is a run state: `stateWord` answers null for every other one.
        <RunBadge run={mark as RunState} />
      ) : (
        <span className="kb-runbadge">
          <span className="kb-runbadge__mark" aria-hidden="true">
            <StateMark state={mark} />
          </span>
          <span className="kb-runbadge__word">{phaseWord(phase)}</span>
        </span>
      )}
      <span className="kb-convview__name" title={name} dir="auto">
        {name}
      </span>
    </div>
  );
}
