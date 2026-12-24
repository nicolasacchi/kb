// The list of the To review page over the rows a surface holds already. No read of its own.

import { useMemo } from "react";
import type { HubRow } from "../hub/termHub";
import { useLookedMarks } from "../looked";
import { useTermAttention } from "../notify/attention";
import { toReview, type ReviewItem } from "./reviewModel";

export function useToReview(rows: readonly HubRow[]): ReviewItem[] {
  const looks = useLookedMarks();
  const marks = useTermAttention();
  return useMemo(() => toReview(rows, looks, marks), [rows, looks, marks]);
}
