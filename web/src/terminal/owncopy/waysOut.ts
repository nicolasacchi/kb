// What the operator can ask of a session in a copy that kb made: a pull request, or its work brought into the main
// folder's branch. kb only writes the request; the agent does the work. Pure.

import type { TermChangesAnswer } from "../../api/generated/TermChangesAnswer";
import { nothingHere } from "../changesview/copies";

export interface WayOut {
  label: string;
  text: string;
}

/** The one request that fits this copy, or null: it is none of kb's, there is nothing to bring anywhere, or nowhere. */
export function wayOut(a: TermChangesAnswer): WayOut | null {
  const p = a.place;
  if (p?.own_copy === undefined || p.branch === null || nothingHere(a)) return null;
  const { main_branch: into, remote } = p.own_copy;
  const first = "First commit what belongs to it and run the checks of the project.";
  const keep = "Keep this copy and its branch.";
  if (remote) {
    return {
      label: "Ask for a pull request",
      text: `Please open a pull request for the work on the branch ${p.branch}. ${first} Then push this branch and open the pull request. Do not merge it. ${keep}`,
    };
  }
  if (into === undefined || into === p.branch) return null;
  return {
    label: `Ask to bring it into ${into}`,
    text:
      `Please bring the work on the branch ${p.branch} into ${into}, in the main folder of this project. ${first} ` +
      `Then look at the main folder: stop and tell me if it has changes that are not committed, if it is not on ${into}, or if another session works there. ` +
      `Do not push anything. ${keep}`,
  };
}
