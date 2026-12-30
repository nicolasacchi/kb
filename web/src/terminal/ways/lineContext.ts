// WAYS-BUTTON - what the line above the prompt says and does (`WayStartLine.tsx`). Null: there is no line.

import { createContext } from "react";
import type { TermWayStep } from "../../api/generated/TermWayStep";
import type { WaysActs } from "./useWaysActs";
import type { Pressed, StartLine } from "./waysModel";

export interface WaysLineFacts {
  termId: string;
  request: string;
  line: StartLine;
  step: TermWayStep | null;
  /** This browser's own press, when it is the one the line is about. */
  mine: Pressed | null;
  acts: WaysActs;
  /** The first message went. */
  onSent(): void;
}

export const WaysLineContext = createContext<WaysLineFacts | null>(null);
