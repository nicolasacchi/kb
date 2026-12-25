// Mounted once at the app root: what was looked at is the same on every device (`lookedSync.ts`). Asks the daemon
// nothing before something on the page reads a mark, and never for a caller the terminal tier does not admit.

import { useEffect } from "react";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { useIdentity } from "../hooks/useArtifactHost";
import { adoptMarks, useMarksWanted } from "./looked";
import { fetchLooked, keepSending, marksOf, TERM_LOOKED_KEY } from "./lookedSync";

export function LookedSync() {
  const admitted = useIdentity()?.terminal_admitted === true;
  const wanted = useMarksWanted();
  return admitted && wanted ? <Sync /> : null;
}

function Sync(): null {
  const qc = useQueryClient();
  const { data } = useQuery({
    queryKey: TERM_LOOKED_KEY,
    queryFn: ({ signal }) => fetchLooked(signal),
    staleTime: Infinity,
  });
  useEffect(() => {
    if (data !== undefined) adoptMarks(marksOf(data));
  }, [data]);
  const known = data !== undefined;
  useEffect(() => (known ? keepSending(qc) : undefined), [known, qc]);
  return null;
}
