// TERMNOTIFY - the one place notification wording is built. Inputs are the
// title (the operator's own label, else the scrubbed live title, else the
// fallback) and a project basename only.

import type { ContextReading } from "./contextFull";
import type { AttnEvent } from "./derive";
import { buildHubUrl } from "../hub/termHub";
import type { ToldReading } from "../told/toldModel";

export const TITLE_MAX = 60;

function clip(s: string): string {
  const a = Array.from(s);
  return a.length <= TITLE_MAX ? s : a.slice(0, TITLE_MAX - 1).join("") + "…";
}

export function eventText(e: AttnEvent): string {
  if (e.kind === "summary") {
    if (e.finished === 0) return `${e.count} terminals need attention`;
    if (e.asks === 0) return `${e.count} terminals finished`;
    return `${e.count} terminals need attention or finished`;
  }
  const who = `${clip(e.title)} (${clip(e.project)})`;
  return e.kind === "asks" ? `${who} needs you` : `${who} finished`;
}

/** `group`: one session, or all of a burst. */
export function contextText(group: readonly ContextReading[]): string {
  if (group.length !== 1) return `${group.length} sessions have an almost full context`;
  const [r] = group;
  return `${clip(r.title)} (${clip(r.project)}): context ${Math.floor(r.pct ?? 0)}% full`;
}

/** What the button of a notice about these sessions says. */
export function groupLabel(group: readonly unknown[]): string {
  return group.length === 1 ? "Go" : "Terminals";
}

/** `group`: what one agent told the operator, or all of a burst. The one notice with a text of the session in it. */
export function toldText(group: readonly ToldReading[]): string {
  if (group.length !== 1) return `${group.length} terminals told you something`;
  const [r] = group;
  return `${clip(r.title)} (${clip(r.project)}): ${r.text}`;
}

/** The same as the push message's (`push-sw.js`): one line of a terminal does not take the place of another. */
export function toldTag(group: readonly ToldReading[]): string {
  return group.length === 1 ? `kb-told-${group[0].termId}-${group[0].text}` : "kb-told-summary";
}

export function contextTag(group: readonly ContextReading[]): string {
  return group.length === 1 ? `kb-term-context-${group[0].termId}` : "kb-term-context-summary";
}

export function eventLabel(e: AttnEvent): string {
  return e.kind === "summary" ? "Terminals" : "Go";
}

export function eventUrl(e: AttnEvent): string {
  return e.kind === "summary" ? buildHubUrl() : buildHubUrl({ id: e.termId });
}

export function eventTag(e: AttnEvent): string {
  return e.kind === "summary" ? "kb-term-summary" : `kb-term-${e.termId}`;
}
