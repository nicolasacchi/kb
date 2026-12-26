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

/**
 * The project a session in `cwd` belongs to: the nearest folder on its way up that has rules, else the folder
 * itself, where new ones would go. Null at the root.
 */
export function projectOf(rules: TermRules, cwd: string): string | null {
  const names = cwd.split("/").filter((n) => n !== "").reverse();
  return names.find((n) => textOf(rules, n) !== "") ?? names[0] ?? null;
}

/** Which rules a session in `cwd` gets, by name; empty when none. */
export function rulesFor(rules: TermRules, cwd: string): string[] {
  const project = projectOf(rules, cwd);
  return [
    ...(rules.everywhere === "" ? [] : ["everywhere"]),
    ...(project !== null && textOf(rules, project) !== "" ? [project] : []),
  ];
}
