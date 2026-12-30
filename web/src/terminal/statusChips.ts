// BHEAD — the typed status the live-status row carries (model, context %, cost,
// permission mode, git branch) as header chips. Pure: the panel reads the row
// through the existing live-status query; nothing here scrapes terminal bytes.
// An absent field is an absent chip; the header is the single home of these
// chips (D7). A value that is not a finite in-range number (null, a string, NaN,
// Infinity, negative cost, context outside 0..100) is an absent chip: never 0,
// never NaN, never a guess. The field paths feeding the status beat are the
// documented statusLine payload (see plugins/kb-memory/hooks/kb-status-tee.sh).

import type { LiveStatusInfo } from "../api/generated/LiveStatusInfo";
import { unsavedNote } from "../lib/unsaved";
import { agentName, harnessCaps } from "./harnessCaps";

export interface StatusChip {
  /** Stable key + `data-chip` attribute. */
  id: "save" | "limit" | "model" | "context" | "cost" | "mode" | "branch" | "renderer";
  /** Plain text, never HTML (rendered as a React text child). */
  label: string;
  /** What the chip is, where it came from, and how fresh it can be. */
  title: string;
  /** The `limit` chip's state (limits/limitsModel.ts): the stylesheet gives each its own mark. */
  level?: "nearly" | "used-up";
}

const SOURCE =
  "reported by the harness hook, as of the last live-status poll (updates on session activity, polled every 10 s)";

const describe = (what: string): string => `${what}, ${SOURCE}`;

/** The chips for one live-status `status`, in display order. */
export function statusChips(info: LiveStatusInfo | undefined | null): StatusChip[] {
  if (!info) return [];
  const out: StatusChip[] = [];
  // First: a narrow bar drops chips from the end, and this one is a warning.
  const unsaved = unsavedNote(info.save);
  if (unsaved) out.push({ id: "save", label: unsaved.label, title: unsaved.text });
  if (typeof info.model === "string" && info.model !== "") {
    out.push({ id: "model", label: info.model, title: describe("Model") });
  }
  if (typeof info.context_pct === "number" && Number.isFinite(info.context_pct) && info.context_pct >= 0 && info.context_pct <= 100) {
    out.push({
      id: "context",
      label: `ctx ${Math.round(info.context_pct)}%`,
      title: describe("Context window used"),
    });
  }
  if (typeof info.cost_usd === "number" && Number.isFinite(info.cost_usd) && info.cost_usd >= 0) {
    out.push({ id: "cost", label: `$${info.cost_usd.toFixed(2)}`, title: describe("Session cost so far") });
  }
  const mode = info.permission_mode;
  if (mode === "plan" || mode === "accept" || mode === "bypass") {
    out.push({ id: "mode", label: mode, title: describe("Permission mode") });
  }
  if (typeof info.branch === "string" && info.branch !== "") {
    out.push({ id: "branch", label: info.branch, title: describe("Git branch") });
  }
  return out;
}

/**
 * FSR2: the renderer chip. A terminal launched with the harness's own
 * full-screen renderer wears it (a classic terminal gets no chip, so its header
 * DOM is unchanged). It states a fact about THIS terminal from the terminal
 * list, not a live-status value: it leads the row. This is Claude's; the one of
 * a harness that keeps the Conversation view says so.
 */
export const RENDERER_CHIP: StatusChip = {
  id: "renderer",
  label: "Own screen",
  title: "Claude's full-screen renderer (it was started with \"Full screen\"). The Conversation view, the live tail, and Read and Find over scroll-back are not available for this terminal.",
};

function rendererChip(harness: string): StatusChip {
  if (!harnessCaps(harness, "fullscreen").conversation) return RENDERER_CHIP;
  return {
    ...RENDERER_CHIP,
    title: `${agentName(harness)}'s full-screen renderer (it was started with "Full screen"). It scrolls its own history, so Read and Find see only the screen. The Conversation view has all of it.`,
  };
}

/** `chips` with the renderer chip first when the terminal is fullscreen; otherwise `chips` itself. */
export function withRendererChip(chips: StatusChip[], renderer: "fullscreen" | undefined, harness: string): StatusChip[] {
  return renderer === "fullscreen" ? [rendererChip(harness), ...chips] : chips;
}
