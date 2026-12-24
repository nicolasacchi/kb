import { useSyncExternalStore } from "react";
import { openTerminals, subscribeOpenTerminals, type OpenTerminal } from "./enginePool";

/** The terminals this browser tab holds, in the order they were opened. */
export function useOpenTerminals(): readonly OpenTerminal[] {
  return useSyncExternalStore(subscribeOpenTerminals, openTerminals);
}
