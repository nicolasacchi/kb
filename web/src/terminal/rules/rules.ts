// What the page says about the rules of new sessions. Which of them a session gets is the daemon's to say
// (`compose` in terminal/rules.rs); this mirrors it to name them before a launch.

import type { TermRules } from "../../api/generated/TermRules";

/** The daemon's bound (`MAX_TEXT_BYTES`). */
export const MAX_RULES_BYTES = 4096;

/** The tools that take such a text when they start. */
export const takesRules = (harness: string): boolean => harness === "claude" || harness === "omp";

/** The text of a project, or with null the one of everywhere; "" for none. */
export function textOf(rules: TermRules, project: string | null): string {
  if (project === null) return rules.everywhere;
  return rules.projects.find((p) => p.project === project)?.text ?? "";
}

const namesUp = (path: string): string[] => path.split("/").filter((n) => n !== "").reverse();

/** The nearest folder on the way up from `path` that has rules. */
export const ruledOn = (rules: TermRules, path: string): string | null =>
  namesUp(path).find((n) => textOf(rules, n) !== "") ?? null;

/**
 * The project a session in `cwd` belongs to: the nearest folder on its way up that has rules; then the same from
 * `main`, the main folder of its repository, so a copy has those of its project; else that main folder, or without
 * one the folder itself, where new ones would go. Null at the root.
 */
export function projectOf(rules: TermRules, cwd: string, main: string | null = null): string | null {
  return ruledOn(rules, cwd) ?? (main === null ? null : ruledOn(rules, main)) ?? namesUp(main ?? cwd)[0] ?? null;
}

/** Which rules a session in `cwd` gets, by name; empty when none. */
export function rulesFor(rules: TermRules, cwd: string, main: string | null = null): string[] {
  const project = projectOf(rules, cwd, main);
  return [
    ...(rules.everywhere === "" ? [] : ["everywhere"]),
    ...(project !== null && textOf(rules, project) !== "" ? [project] : []),
  ];
}
