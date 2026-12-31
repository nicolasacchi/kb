// A new project from a repository, in words: what is wrong with an address, how far it is, and why it failed. Pure.

import { TermsApiError } from "../../api/terms";
import { launchHarnessLabel } from "../../lib/termLaunch";
import { launchRefusal } from "../launches/startTerminal";
import { shownFolder } from "../starts/startsModel";
import type { TermClone, TermCloneLook, TermRepo } from "./clonesApi";

/** From this size on "only the latest version" is offered before anything is fetched (KiB). */
const LARGE_KIB = 200 * 1024;
/** So many of the person's own are offered at once. */
const OFFERED = 5;

/** An address without the name and the password that stand before its `@`: they never leave this page. */
export function withoutPassword(text: string): { text: string; had: boolean } {
  const clean = text.replace(/^(\s*https?:\/\/)[^/\s]*@/i, "$1");
  return { text: clean, had: clean !== text };
}

/** Those of the person's own that what was typed is a part of; none once one of them is chosen, or for a whole address. */
export function offeredRepos(repos: readonly TermRepo[], typed: string): TermRepo[] {
  const t = typed.trim().toLowerCase();
  if (/[:@]/.test(t) || repos.some((r) => r.name.toLowerCase() === t)) return [];
  return repos.filter((r) => r.name.toLowerCase().includes(t)).slice(0, OFFERED);
}

export const isLargeRepo = (repos: readonly TermRepo[], typed: string): boolean =>
  repos.some((r) => r.name.toLowerCase() === typed.trim().toLowerCase() && r.kib >= LARGE_KIB);

/** What is wrong with the address, or null. */
export function lookIssue(look: TermCloneLook): string | null {
  switch (look.state) {
    case "ready":
      return look.name === undefined ? "Folders with this name are there already. Type another one." : null;
    case "password":
      return "There is a password in this address. Take it out: kb uses the login of the machine it runs on.";
    case "protocol":
      return "This address starts in a way kb does not take. Use one with https, or one like git@github.com:owner/name.";
    case "no-git":
      return "The machine kb runs on has no git. Install it first.";
    default:
      return "This is no address of a repository. Copy it from the page of the repository, or type owner/name.";
  }
}

/** What of it is wanted: a branch, a pull request, or null for all of it. */
export function wantedPart(look: Pick<TermCloneLook, "branch" | "pull">): string | null {
  if (look.pull !== undefined) return `Pull request ${look.pull}`;
  return look.branch === undefined ? null : `Branch ${look.branch}`;
}

/** What a tool that asks nothing about a new folder means for a repository of somebody else, or null. */
export const noQuestion = (harness: string): string | null =>
  harness === "omp" || harness === "opencode"
    ? `${launchHarnessLabel(harness)} does not ask whether you trust this repository. What it brings for ${launchHarnessLabel(harness)} can run at once.`
    : null;

const UPDATE = "The terminal service must be updated before kb can fetch a repository.";

/** Why kb did not even begin. */
export function repoRefusal(e: unknown): string {
  if (e instanceof TermsApiError) {
    switch (e.type) {
      case "urn:kb:errors:terminal-runner-too-old":
        return UPDATE;
      case "urn:kb:errors:terminal-not-found":
        return "The folder it goes in is not there.";
      case "urn:kb:errors:terminal-denied":
        return "kb may not make a folder there.";
      case "urn:kb:errors:terminal-conflict":
        return "Other repositories are being fetched now. Try again when one is done.";
    }
    // A daemon from before the route.
    if (e.type === null && (e.status === 404 || e.status === 405)) return "kb must be updated before it can fetch a repository.";
    return launchRefusal(e);
  }
  return "No answer came. Press again: kb does not fetch it twice.";
}

function amount(bytes: number): string {
  const mb = bytes / (1024 * 1024);
  if (mb >= 1024) return `${(mb / 1024).toFixed(1)} GB`;
  return `${mb < 10 ? mb.toFixed(1) : Math.round(mb)} MB`;
}

/** How far it is, or what became of it, in one line. */
export function cloneLine(c: TermClone): string {
  if (c.state === "failed") return whyLine(c);
  if (c.state === "made") {
    if (c.not_started !== undefined) return `The project is there. Its session did not start: ${c.not_started}`;
    return c.waits ? `The project is there. ${launchHarnessLabel(c.harness)} starts now.` : "The project is there. No session was started in it.";
  }
  const at = c.percent === undefined ? "" : `, ${c.percent}%`;
  switch (c.step) {
    case "getting":
      return `Fetching it${at}${c.bytes === undefined ? "" : `, ${amount(c.bytes)} so far`}`;
    case "unpacking":
      return `Unpacking it${at}`;
    case "writing":
      return `Writing the files${at}`;
    default:
      return "Asking for it";
  }
}

const WHY: Readonly<Record<string, string>> = {
  "not-found": "It was not found, or this machine has no access to it. Check the address, and whether you are signed in on this machine.",
  "no-key": "The server took no key of this machine. Use the address that starts with https, or add the key there.",
  "unknown-host": "This machine has never spoken with that server. Connect to it once in a terminal with ssh, then try again.",
  "no-branch": "The branch or pull request of this address is not there any more.",
  full: "There is not enough space on the disk.",
  "too-big": "It is too large for kb.",
  slow: "It took too long.",
  network: "The network or the server failed.",
  denied: "kb may not write in the folder it goes in.",
  "no-git": "The machine kb runs on has no git. Install it first.",
  modules: "A repository inside it could not be fetched.",
  stopped: "Stopped.",
  interrupted: "The terminal service was restarted while it ran.",
};

function whyLine(c: TermClone): string {
  const left = c.left === undefined ? "Nothing of it was left." : `What was fetched is still here, you can delete it: ${shownFolder(c.left)}`;
  return `${WHY[c.why ?? ""] ?? "git gave an error."} ${left}`;
}

/** "Only the latest version" can help it, and it is not that already. */
export const mayBeSmaller = (c: TermClone): boolean =>
  !c.latest && (c.state === "making" ? c.large : c.state === "failed" && (c.large || ["too-big", "slow", "full"].includes(c.why ?? "")));
