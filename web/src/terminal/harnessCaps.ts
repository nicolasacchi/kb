// One capability table for the terminal SPA's per-harness questions. A new
// `harness === "..."` literal elsewhere in the terminal code is a review finding:
// add a cell here instead. Pure: no React, no xterm.

export type HarnessCaps = {
  /** Scrolling up (desktop wheel, phone drag) may open the Conversation view by itself. */
  convAutoOpen: boolean;
  /** `/bg` and Left hand the conversation to the harness's background supervisor: confirm first. */
  backgroundGuard: boolean;
};

const TABLE: Record<string, HarnessCaps & { name: string }> = {
  claude: { convAutoOpen: true, backgroundGuard: true, name: "Claude" },
  omp: { convAutoOpen: true, backgroundGuard: false, name: "omp" },
};

const UNKNOWN: HarnessCaps & { name: string } = { convAutoOpen: false, backgroundGuard: false, name: "The agent" };

function row(harness: string): HarnessCaps & { name: string } {
  return Object.prototype.hasOwnProperty.call(TABLE, harness) ? TABLE[harness] : UNKNOWN;
}

export function harnessCaps(harness: string): HarnessCaps {
  const { convAutoOpen, backgroundGuard } = row(harness);
  return { convAutoOpen, backgroundGuard };
}

/** The name the UI uses for the running agent. */
export function agentName(harness: string): string {
  return row(harness).name;
}
