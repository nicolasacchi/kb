// The words the Memory page says about one memory. A project is named without the "memory-" of its corpus.

import type { RecallHit } from "../api/client";
import type { MemoryReach } from "../api/generated/MemoryReach";
import type { MemoryVerdict } from "../api/generated/MemoryVerdict";
import { groupedNumber } from "./numberText";

export const projectName = (kb: string): string => kb.replace(/^memory-(?=.)/, "");

/** Who gets a memory, inside a sentence: "for every project", "for alpha, beta". */
export function reachText(reach: MemoryReach): string {
  if (reach.every_project) return "for every project";
  return reach.projects.length === 0 ? "for no project" : `for ${reach.projects.join(", ")}`;
}

/** Who would lose a memory that is given up while its double stays. */
export function lostText(lost: MemoryReach | undefined): string {
  if (!lost) return "Every project that gets it now still gets it.";
  if (lost.every_project) return "Other projects will no longer get it.";
  return `No longer given to: ${lost.projects.join(", ")}.`;
}

/** What the owner took from the agents, for the facts of a row. "" when nothing; "useful" is not said here. */
export function setAsideText(verdicts: MemoryVerdict[] | undefined): string {
  if (verdicts?.some((v) => v.verdict === "wrong")) return "set aside";
  const projects = (verdicts ?? []).flatMap((v) => (v.verdict === "not_here" && v.project ? [v.project] : []));
  return projects.length === 0 ? "" : `set aside in ${projects.sort().join(", ")}`;
}

/** "3 days ago". Empty when the age is not known. */
export function ageText(days: number | null | undefined): string {
  if (days == null || !Number.isFinite(days)) return "";
  const whole = Math.max(0, Math.floor(days));
  if (whole === 0) return "today";
  if (whole === 1) return "yesterday";
  if (whole < 60) return `${whole} days ago`;
  if (whole < 730) return `${Math.floor(whole / 30)} months ago`;
  return `${Math.floor(whole / 365)} years ago`;
}

export function givenText(times: number): string {
  if (times === 0) return "not given yet";
  return `given to agents ${times === 1 ? "once" : `${groupedNumber(times)} times`}`;
}

/** The projects a memory is linked to beside the one it is shown under: "also in beta". */
export function linkedText(h: RecallHit, group: string | null): string {
  if (h.global) return "";
  const names = [...new Set((h.linked_kbs ?? []).map(projectName))].filter((name) => name !== group).sort();
  return names.length === 0 ? "" : `${group === null ? "for" : "also in"} ${names.join(", ")}`;
}
