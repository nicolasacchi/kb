// What the Ideas page and the points of an answer say about ideas. Pure.

import type { IdeaAdd } from "../../api/generated/IdeaAdd";
import type { ProjectIdea } from "../../api/generated/ProjectIdea";
import { cwdBasename } from "../binding";
import type { Point } from "../points/points";

/** The page's address. No terminal id has an underscore, so it can never be a terminal's. */
export const IDEAS_PATH = "/terminals/_ideas";

/** The daemon's bound on a title (`MAX_TITLE_CHARS`), and what reads well in a list. */
export const MAX_TITLE_CHARS = 160;
const GOOD_TITLE_CHARS = 110;

/** Asks an agent for ideas, in the words of its own tools. */
export const ASK_FOR_IDEAS =
  'Think about what else is worth building or improving in this project, from what you know of it. Build nothing yet: write each proposal down with kb idea add "<one line>" --body "<why, how, how much work>" (kb idea list shows what is there already), then tell me which ones you would start with.';

/** The tools that say when they are ready for their first message. */
export const HARNESSES = ["claude", "omp"] as const;
export const isHarness = (h: string | null | undefined): boolean => HARNESSES.some((x) => x === h);

export interface IdeaGroup {
  project: string;
  ideas: readonly ProjectIdea[];
}

/** What is not done, by project; the project with the newest idea first, and in it the newest first. */
export function groupIdeas(ideas: readonly ProjectIdea[]): IdeaGroup[] {
  const by = new Map<string, ProjectIdea[]>();
  for (const idea of [...ideas].sort((a, b) => b.created_unix - a.created_unix)) {
    if (idea.state === "done") continue;
    const list = by.get(idea.project);
    if (list === undefined) by.set(idea.project, [idea]);
    else list.push(idea);
  }
  return [...by].map(([project, list]) => ({ project, ideas: list }));
}

/** The project of a folder: what the daemon calls it (a working copy belongs to its repository), else its name. */
export const projectOf = (t: { project?: string | null; cwd: string | null | undefined }): string | null => t.project ?? cwdBasename(t.cwd);

/** A point of an answer as an idea: its first sentence, and all of it when that is not the whole. */
export function ideaOf(point: Point, from: { cwd: string; project?: string; harness: string; session: string }): IdeaAdd | null {
  const project = projectOf(from);
  const text = point.full;
  if (project === null || text === "") return null;
  const end = text.search(/[.;:](?=\s)/);
  const first = end > 0 ? text.slice(0, end) : text;
  const title = first.length > GOOD_TITLE_CHARS ? `${first.slice(0, GOOD_TITLE_CHARS - 1).trimEnd()}…` : first;
  return {
    project,
    title,
    cwd: from.cwd,
    by: { harness: from.harness, session: from.session },
    ...(title === text ? {} : { body: text }),
  };
}
