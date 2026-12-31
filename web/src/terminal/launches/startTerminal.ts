// The one way the page starts a terminal the operator chose: the launch dialog
// and the saved launches both come here, so the request, what it remembers, the
// first prompt (pasted without Enter by the terminal's own panel) and the
// keyboard are the same for both. So is the fact that a launch is under way:
// while one waits for its answer, neither offers another.

import { useSyncExternalStore } from "react";
import { forgetGoneTermCwd, saveLastTermHarness, saveRecentTermCwd, saveTermFullscreen } from "../../api/prefs";
import { getFullscreenHarnesses, launchTerm, TermsApiError } from "../../api/terms";
import { continueBody, isLaunchHarness, launchBody, validateCwd } from "../../lib/termLaunch";
import { askFocus, type Press } from "../focusIntent";
import { afterStart } from "../groups/groupMoves";
import { firstPromptIssue, firstPromptPresent, firstPromptText } from "../hub/firstPrompt";
import { stashFirstPrompt } from "../hub/firstPromptStash";
import { withLook } from "../liveLook";
import { rememberModel } from "../model/models";
import type { TermLaunch } from "./launchesApi";

export interface LaunchTarget {
  harness: string;
  cwd: string;
  /** The session to go on with, and what it is called. */
  sid?: string;
  name?: string;
  /** The tool that session is from, when it goes on in another. */
  from?: string;
  /** Set: it runs already, and a second copy was asked for ("Go on here anyway"). */
  secondCopy?: true;
  renderer?: "fullscreen";
  /** Set: without the operator's rules for new sessions. */
  rules?: false;
  /** The model a fresh session starts on. */
  model?: string;
  /** Its folder is new: the tool may ask about it first, so the first prompt waits until the tool is ready. */
  fresh?: true;
  /** The folder to offer the next time, when `cwd` is a copy made for this session alone. */
  offerAgain?: string;
  /** The id of the named group it starts in, as chosen. Absent: where its session stands, else by its project. */
  group?: string;
}

/** The launch that waits for its answer, by the signal that ends the wait. */
let underWay: AbortSignal | null = null;
const listeners = new Set<() => void>();

function setUnderWay(next: AbortSignal | null): void {
  underWay = next;
  listeners.forEach((l) => l());
}
function subscribe(l: () => void): () => void {
  listeners.add(l);
  return () => {
    listeners.delete(l);
  };
}

/** A launch was sent, and is neither answered nor given up. */
export const launchUnderWay = (): boolean => underWay !== null;

export function useLaunchUnderWay(): boolean {
  return useSyncExternalStore(subscribe, launchUnderWay, launchUnderWay);
}

/** `work` counts as the launch that is under way until it is over, or until `signal` ends the wait. */
export function whileUnderWay<T>(signal: AbortSignal, work: Promise<T>): Promise<T> {
  const done = (): void => {
    if (underWay === signal) setUnderWay(null);
  };
  setUnderWay(signal);
  signal.addEventListener("abort", done, { once: true });
  return work.finally(done);
}

/** The id of the new terminal, or null when `signal` ended the wait first. Rejects when the launch was refused. */
export async function startTerminal(
  target: LaunchTarget,
  prompt: string,
  press: Press,
  signal: AbortSignal,
): Promise<string | null> {
  const body =
    target.sid === undefined
      ? launchBody(target.harness, target.cwd, undefined, target.renderer)
      : continueBody(target.harness, target.cwd, target.sid);
  if (target.rules === false) body.rules = false;
  if (target.sid !== undefined && target.secondCopy === true) body.second_copy = true;
  if (target.sid === undefined && target.model !== undefined) body.model = target.model;
  if (target.group !== undefined) body.group = target.group;
  const answer = await whileUnderWay(signal, launchTerm(withLook(body), signal));
  const { id } = answer;
  if (signal.aborted) return null;
  afterStart(id, target.group, answer);
  saveLastTermHarness(target.harness);
  saveRecentTermCwd(target.offerAgain ?? target.cwd);
  forgetGoneTermCwd(target.cwd);
  // Only where there was a choice: one that could not be made is not "no". A session that goes on has none.
  if (target.sid === undefined && getFullscreenHarnesses().includes(target.harness)) {
    saveTermFullscreen(target.harness, target.renderer === "fullscreen");
  }
  if (body.model !== undefined) rememberModel(target.harness, body.model);
  if (firstPromptPresent(prompt)) stashFirstPrompt(id, firstPromptText(prompt), target.fresh === true);
  askFocus(id, press);
  return id;
}

/** The session of the start runs already (`terminal/holders.rs`). */
const SESSION_RUNNING_TYPE = "urn:kb:errors:session-running";

/** The sentence of the refusal of a session that runs already, or null for any other. */
export function stillRunning(e: unknown): string | null {
  if (!(e instanceof TermsApiError) || e.type !== SESSION_RUNNING_TYPE) return null;
  // Its detail is written to be read as it is; the title before it says nothing more.
  return e.message.replace(/^[^:]*:\s*/, "");
}

/** Any other problem+json refusal reads "<title>: <detail>" (TermsApiError); shown verbatim. */
export function launchRefusal(e: unknown): string {
  const running = stillRunning(e);
  if (running !== null) return running;
  return (e instanceof Error ? e.message : String(e)).replace(/:\s*$/, "");
}

/** The runner found no folder there (`runner/launch.rs`). */
export function isFolderGone(e: unknown): boolean {
  return e instanceof Error && e.message.includes("not an existing directory");
}

export function savedTarget(l: TermLaunch): LaunchTarget {
  return {
    harness: l.harness,
    cwd: l.cwd,
    ...(l.renderer === "fullscreen" ? { renderer: "fullscreen" as const } : {}),
    ...(l.model !== undefined ? { model: l.model } : {}),
  };
}

/** What the dialog would refuse before it sends anything, or null. */
export function savedIssue(l: TermLaunch): string | null {
  if (!isLaunchHarness(l.harness)) return "unknown harness";
  return validateCwd(l.cwd) ?? firstPromptIssue(l.prompt ?? "");
}
