// Mounted by NotifyHost while this browser's own notifications are on: they follow the operator's quiet hours. Read
// once, and again when `term.quiet` says that they changed. The same answer has the devices that get push messages: the
// page is silent about what they tell (`pushTells`), so while this browser is one of them it looks now and then whether
// the daemon still knows it. No event tells of that.

import { useEffect } from "react";
import { useQuery } from "@tanstack/react-query";
import { readPush, registered } from "./device";
import { TERM_PUSH_KEY } from "./pushApi";
import { setQuiet } from "./quietHours";

export const DEVICE_LOOK_MS = 10 * 60_000;

export function QuietReader(): null {
  const { data } = useQuery({
    queryKey: TERM_PUSH_KEY,
    queryFn: ({ signal }) => readPush(signal),
    staleTime: Infinity,
    refetchInterval: () => (registered() === null ? false : DEVICE_LOOK_MS),
    refetchIntervalInBackground: true,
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
