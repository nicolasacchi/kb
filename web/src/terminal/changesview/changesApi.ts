// The changed files of a terminal's folder: `GET /api/terms/{id}/changes?base=`. Names and line counts; the text of
// a file is asked for by itself (`rail/changes/diffApi.ts`). Expected states are 200s, a refusal or an outage is a
// DriveError.

import type { TermChangedFile } from "../../api/generated/TermChangedFile";
import type { TermChangesAnswer } from "../../api/generated/TermChangesAnswer";
import { DriveError } from "../phone/driveApi";
import { getTerm, type ChangesBase } from "../rail/changes/diffApi";
import type { StateWords } from "../rail/changes/diffModel";
import { signatureOf } from "./reviewStore";

const STATES: readonly TermChangesAnswer["state"][] = ["listed", "not-a-repo", "no-git", "no-base", "on-base", "runner-too-old"];

/** Validate the wire answer; an unknown state is an error, never a guess. */
export function parseChanges(raw: unknown): TermChangesAnswer {
  const o = raw as Partial<TermChangesAnswer> | null;
  const state = STATES.find((s) => s === o?.state);
  if (!o || state === undefined || !Array.isArray(o.files)) {
    throw new DriveError(502, null, "The list of changes was not understood.");
  }
  return {
    state,
    base_label: typeof o.base_label === "string" ? o.base_label : null,
    files: o.files.filter((f) => typeof f?.path === "string" && typeof f.stamp === "string"),
    more: typeof o.more === "number" ? o.more : 0,
    unnamed: typeof o.unnamed === "number" ? o.unnamed : 0,
    truncated: o.truncated === true,
  };
}

export async function fetchChanges(termId: string, base: ChangesBase, signal?: AbortSignal): Promise<TermChangesAnswer> {
  return parseChanges(await getTerm(termId, `changes?base=${base}`, signal));
}

/** Whether two answers show the same files with the same text. */
export function sameChanges(a: TermChangesAnswer, b: TermChangesAnswer): boolean {
  return (
    a.state === b.state &&
    a.more === b.more &&
    a.unnamed === b.unnamed &&
    a.files.length === b.files.length &&
    a.files.every((f, i) => f.path === b.files[i]?.path && signatureOf(f) === signatureOf(b.files[i]))
  );
}

export const BASE_WORDS: Readonly<Record<ChangesBase, string>> = {
  head: "Not committed yet",
  branch: "Everything on this branch",
};

export const STATUS_WORDS: Readonly<Record<TermChangedFile["status"], string>> = {
  added: "New",
  modified: "Changed",
  deleted: "Deleted",
  untracked: "New",
};

/** What stands in the place of the files, or null while there are some to show. */
export function emptyWords(a: TermChangesAnswer, base: ChangesBase): StateWords | null {
  switch (a.state) {
    case "listed":
      if (a.files.length > 0) return null;
      if (a.unnamed > 0) return { kind: "empty", title: "Nothing to show", reason: "What changed are files that are never shown: keys and .env files." };
      return base === "head"
        ? { kind: "empty", title: "No changes", reason: "Everything in this folder is committed." }
        : { kind: "empty", title: "No changes", reason: "This folder is the same as where the branch started." };
    case "on-base":
      return {
        kind: "empty",
        title: "Nothing committed on this branch yet",
        reason: `The last commit is one of ${a.base_label ?? "the main branch"}. What is not committed yet is in the other list.`,
      };
    case "no-base":
      return {
        kind: "empty",
        title: "Nothing to compare with",
        reason: "This repository has no main branch that this one started from.",
      };
    case "not-a-repo":
      return { kind: "empty", title: "Not a git folder", reason: "Changes are read from git, and this terminal's folder is not in a repository." };
    case "no-git":
      return { kind: "degraded", title: "git is not installed", reason: "The host runner could not find git." };
    case "runner-too-old":
      return { kind: "degraded", title: "Update kb-term on the host", reason: "The host runner is older than this page and cannot list changes." };
  }
}

/** How a failed request for the list reads. */
export function failureWords(e: unknown): StateWords {
  const status = e instanceof DriveError ? e.status : 0;
  if (status === 404) {
    return { kind: "degraded", title: "The folder cannot be read now", reason: "The terminal is not there any more, or its folder is gone." };
  }
  if (status === 503) {
    return { kind: "degraded", title: "Terminal runner unavailable", reason: "The host runner did not answer. Try again in a moment." };
  }
  return { kind: "degraded", title: "Could not load the changes", reason: e instanceof Error ? e.message : "The request failed." };
}
