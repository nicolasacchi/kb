// FSR2 - whether the runner can launch Claude's full-screen renderer. The
// capability rides the terminal list (`launch_renderers`, relayed from the
// runner's ping) and is published beside the `["terms"]` query exactly like
// the `max_terms` limit (`api/terms.ts`): absent (an older runner or daemon,
// or a failed probe) means "no", and the launcher then hides the choice.
import { useSyncExternalStore } from "react";
import { getLaunchRenderers, subscribeLaunchRenderers } from "../../api/terms";

export function useCanLaunchFullscreen(): boolean {
  const r = useSyncExternalStore(subscribeLaunchRenderers, getLaunchRenderers, () => null);
  return r !== null && r.includes("fullscreen");
}

/** The one line the launcher shows under the choice: what a full-screen Claude gives up. */
export const FULLSCREEN_GIVES_UP = "Gives up the Conversation view, live tail, and Read and Find over scroll-back.";
