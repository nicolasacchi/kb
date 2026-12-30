import { currentDaemonBase } from "./base";
import type { ProjectCorporaResponse } from "./generated/ProjectCorporaResponse";

/** The corpora of a project, by any name a page knows it by, and the corpora somebody outside can see. "" asks only for those. */
export async function fetchProjectCorpora(project: string, signal?: AbortSignal): Promise<ProjectCorporaResponse> {
  const q = project === "" ? "" : `?project=${encodeURIComponent(project)}`;
  const r = await fetch(`${currentDaemonBase()}/api/project-corpora${q}`, { headers: { Accept: "application/json" }, signal });
  if (!r.ok) throw new Error(`corpora of a project: ${r.status}`);
  return (await r.json()) as ProjectCorporaResponse;
}
