// BPH-S3 — the one line the Conversation view shows when its terminal is paused: the transcript below is
// the last capture (capture wins, nothing live is mixed in) and the way forward is Resume. Reads the
// shared `["terms"]` cache only (enabled:false never fetches), so it adds no request to the rail.

import type { ReactElement } from "react";
import { useQuery } from "@tanstack/react-query";
import { termsQueryOptions } from "../useTerms";
import { pauseCopy } from "./pauseCopy";
import { isPausedRow } from "./pauseModel";
import "./pause.css";

export function PausedBanner({ termId }: { termId: string }): ReactElement | null {
  const q = useQuery({ ...termsQueryOptions, enabled: false });
  const row = q.data?.find((t) => t.id === termId);
  if (row === undefined || !isPausedRow(row)) return null;
  return (
    <p className="kb-pause__banner" role="note" data-testid="pause-conv-banner">
      {pauseCopy.conversationBanner}
    </p>
  );
}
