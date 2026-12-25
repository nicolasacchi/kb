// Mounted by NotifyHost while this browser's own notifications are on: they follow the operator's quiet hours. Read
// once, and again when `term.quiet` says that they changed.

import { useEffect } from "react";
import { useQuery } from "@tanstack/react-query";
import { TERM_PUSH_KEY, fetchPush } from "./pushApi";
import { setQuiet } from "./quietHours";

export function QuietReader(): null {
  const { data } = useQuery({
    queryKey: TERM_PUSH_KEY,
    queryFn: ({ signal }) => fetchPush(signal),
    staleTime: Infinity,
    retry: false,
  });
  // Absent from an older daemon.
  const quiet = data?.quiet ?? null;
  useEffect(() => {
    setQuiet(quiet);
    return () => setQuiet(null);
  }, [quiet]);
  return null;
}
