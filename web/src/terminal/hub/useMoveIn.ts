import { useSyncExternalStore } from "react";
import { getMoveIn, subscribeMoveIn } from "../../api/terms";

/** An idle session that runs outside kb can be moved here: the machine has it on and its terminal service can do it. */
export function useMoveIn(): boolean {
  return useSyncExternalStore(subscribeMoveIn, getMoveIn, getMoveIn);
}
