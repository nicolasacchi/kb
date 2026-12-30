// WAYS-BUTTON - made-up plans and steps for the tests, and the daemon's reasons as it writes them
// (`TermWayWhy::words`, crates/kb-server/src/terminal/way.rs). The Record makes a new reason show up here.
import { vi } from "vitest";
import type { TermWayNo } from "../../api/generated/TermWayNo";
import type { TermWayPlan } from "../../api/generated/TermWayPlan";
import type { TermWayStep } from "../../api/generated/TermWayStep";
import type { TermWayWhy } from "../../api/generated/TermWayWhy";
import type { TermRow } from "../../api/terms";

export const REASONS: Record<TermWayWhy, string> = {
  "too-old": "Needs the newer kb and kb-term on this computer.",
  "no-runner": "The terminals do not answer now. Try again in a moment.",
  first: "This is the first message, so there is nothing to go back to.",
  "not-open": "This conversation is not open in a terminal.",
  "open-twice": "This conversation is open in two terminals. Close one first.",
  "open-elsewhere": "The earlier way is open in another terminal.",
  pausing: "This terminal is being paused.",
  asks: "The program is asking something. Answer it first.",
  works: "It is working. Stop it first, or try another way.",
  "works-now": "It is working. This is possible when it stops.",
  beside: "A command is still running in the background. Wait or stop it first.",
  "beside-unknown": "kb cannot see whether something still runs in the background here. It knows after the next answer.",
  queued: "A message is waiting to be sent here. Send it or remove it first.",
  text: "There is text on the prompt. Send it or clear it first.",
  unread: "kb cannot see whether the prompt is empty, so it does not touch this terminal.",
  changed: "Text came on the prompt meanwhile. Nothing was changed.",
  left: "kb could not see its own text on the prompt, so it did not send it. Clear the prompt and try again.",
  saving: "kb is still saving this conversation. Try again in a moment.",
  "no-file": "The original file of this conversation is no longer on this computer. You can continue it with Hand over.",
  "no-earlier-file": "The original file of the earlier way is no longer on this computer. You can still read it in kb.",
  "no-folder": "The folder of this conversation is no longer there.",
  "not-recognised": "kb does not recognise this version's files, so it did not copy anything.",
  "open-call": "A command before this point never ended, so kb did not copy anything.",
  "no-message": "kb did not find this message in the original file of the conversation.",
  "too-large": "The file of this conversation is too large to copy.",
  "two-places": "This conversation is on this computer in two places, so kb did not copy anything.",
  "not-copied": "kb could not copy the conversation on this computer.",
  "other-session": "The terminal opened a different conversation. The earlier way is still here.",
  "asks-at-start": "The program is asking something. Answer it in the terminal.",
  slow: "It is taking longer than usual. The earlier way is safe.",
};

export const mkNo = (why: TermWayWhy, term?: string): TermWayNo => ({ why, words: REASONS[why], ...(term === undefined ? {} : { term }) });

export const mkPlan = (o: Partial<TermWayPlan> = {}): TermWayPlan => ({
  session_id: "s-first",
  harness: "claude",
  first: false,
  in_a_turn: false,
  pictures: 0,
  works: false,
  stopped: false,
  ...o,
});

export const mkStep = (o: Partial<TermWayStep> = {}): TermWayStep => ({
  act: "back",
  request: "r-1",
  term: "t1",
  state: "opened",
  from_session_id: "s-first",
  session_id: "s-copy",
  fresh: true,
  at_unix: 1_000,
  ...o,
});

export const mkTermRow = (o: Partial<TermRow> = {}): TermRow =>
  ({ id: "t1", harness: "claude", cwd: "/synthetic/alpha", session_id: "s-first", pane_dead: false, stale: false, bracket_paste_flag: true, ...o }) as unknown as TermRow;

/** A phone or a computer, for `useIsMobile` and `useCoarsePointer`. */
export const stubScreen = (phone: boolean): void => {
  vi.stubGlobal("matchMedia", (q: string) => ({ matches: phone, media: q, addEventListener() {}, removeEventListener() {} }) as unknown as MediaQueryList);
};
