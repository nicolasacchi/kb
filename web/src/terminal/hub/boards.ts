// ELSEWHERE — the boards (slates) as the Terminals page reads them. Pure.

import type { SlateSummary } from "../../api/slateTypes";
import type { HubGroup } from "./hubGroups";

/** "3 questions for you". */
export const questionsText = (n: number): string => (n === 1 ? "1 question for you" : `${n} questions for you`);

/**
 * The open board of a project, or null. Only when the daemon itself knows the project of one of its terminals: a
 * folder that happens to have the name of a board says nothing about it.
 */
export function boardOf(group: Pick<HubGroup, "project" | "live" | "ended">, slates: readonly SlateSummary[]): SlateSummary | null {
  if (![...group.live, ...group.ended].some((r) => r.term.project === group.project)) return null;
  return slates.find((s) => !s.closed && s.slug === group.project) ?? null;
}
