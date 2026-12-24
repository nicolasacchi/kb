// BPH-S3 — the one line the Conversation view shows when its terminal is paused: the transcript below is
// the last capture (capture wins, nothing live is mixed in) and the way forward is Resume. Reads the
// shared `["terms"]` list through `useTerms`, which the rail's send gate already observes, so it adds no
// request (the query never polls) and the rail's tests' `useTerms` mock covers it.

import type { ReactElement } from "react";
import { useTerms } from "../useTerms";
import { pauseCopy } from "./pauseCopy";
import { isPausedRow } from "./pauseModel";
import "./pause.css";

export function PausedBanner({ termId }: { termId: string }): ReactElement | null {
  const { terms } = useTerms();
  const row = terms.find((t) => t.id === termId);
  if (row === undefined || !isPausedRow(row)) return null;
  return (
    <p className="kb-pause__banner" role="note" data-testid="pause-conv-banner">
      {pauseCopy.conversationBanner}
    </p>
  );
}
