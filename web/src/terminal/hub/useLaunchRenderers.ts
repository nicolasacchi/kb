// FSR2 - whether the runner can launch a harness with its own full-screen
// renderer. The capability rides the terminal list (`launch_renderers` and
// `fullscreen_harnesses`, relayed from the runner's ping) and is published
// beside the `["terms"]` query exactly like the `max_terms` limit
// (`api/terms.ts`): absent (an older runner or daemon, or a failed probe) means
// "no", and the launcher then hides the choice.
import { useSyncExternalStore } from "react";
import { getFullscreenHarnesses, subscribeFullscreenHarnesses } from "../../api/terms";
import { harnessCaps } from "../harnessCaps";

/** The tools this runner can launch with their own full-screen renderer. */
export function useFullscreenHarnesses(): readonly string[] {
  return useSyncExternalStore(subscribeFullscreenHarnesses, getFullscreenHarnesses, getFullscreenHarnesses);
}

export function useCanLaunchFullscreen(harness: string): boolean {
  return useFullscreenHarnesses().includes(harness);
}

/** The one line the launcher shows under the choice: what a full-screen terminal gives up. */
export function fullscreenGivesUp(harness: string): string {
  return harnessCaps(harness, "fullscreen").conversation
    ? "omp scrolls its own history: Read and Find see only the screen. The Conversation view stays. Needs omp 19.3, an older one starts as usual."
    : "Gives up the Conversation view, live tail, and Read and Find over scroll-back.";
}
