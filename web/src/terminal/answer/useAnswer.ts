// The one way to answer an agent's question with a key, for a row, a hover card and the phone's choice bar.
//
// The danger is an answer to a question that is not there any more. What a session REPORTS can be minutes old
// (Claude reports nothing when a question is answered), so an answer names the prompt on the SCREEN: the
// daemon's read hands out the prompt's own lines with a token, the lines are what is shown, and the token goes
// back with the key. The daemon reads the screen again in the same request and writes the key only when it makes
// the same token. So here:
//
//   * no key before a screen was read that is newer than the question, and none where the daemon sees no prompt
//     or not the whole of it; where the program itself shows only a part, the key that refuses alone;
//   * after an answer the keys stay off until the screen shows another prompt or the session asks anew;
//   * Up and Down only move the selection: they carry no token, and the prompt is read again after them;
//   * a press just after an answer appeared, went or changed anywhere on the page counts for nothing.
//
// Screen text is terminal bytes: it is held here, never in a query cache. It is read twice per question (a prompt
// may be drawn a moment after it is reported), after each key, and when somebody asks for it (`look`): a command
// that the program shortened can be opened in the terminal, and nothing reports that. Nothing polls.

import { useCallback, useContext, useEffect, useLayoutEffect, useRef, useState } from "react";
import { QueryClientContext } from "@tanstack/react-query";
import { readTermScreen, type TermPrompt } from "../../api/terms";
import { LIVE_SESSIONS_KEY } from "../../hooks/useLiveSessions";
import { toast } from "../../lib/toast";
import { screenTail } from "../peek/screenTail";
import { choiceKeysFor, type ChoiceButton, type ChoicePlan } from "../phone/choiceKeys";
import {
  DriveError,
  JUST_TYPED_TYPE,
  PROMPT_ABRIDGED_TYPE,
  PROMPT_ANSWERED_TYPE,
  PROMPT_CHANGED_TYPE,
  SCREEN_UNREAD_TYPE,
  sendKeys,
  type Drive,
} from "../phone/driveApi";
import { tellOnce } from "../inputLine";
import { targetsMoved, targetsSettled } from "../pressGuards";
import { SHOWN_COLS, answerKeys, markedOption, movesOnly, optionsOf, refuses, shownLines, withOptions, type Asking } from "./answerModel";

/** The second read of the screen, for a prompt that is drawn after the harness reported it. */
export const SCREEN_AGAIN_MS = 1500;
/** An answer that nothing was heard of by then says so. */
export const ANSWER_LATE_MS = 10_000;
/**
 * An answered prompt that is still on the screen by then did not take the key, and can be answered again. A little
 * longer than the daemon refuses a second answer (`ANSWERED` in `crates/kb-server/src/terminal/ask.rs`).
 */
export const ANSWER_FREE_MS = 31_000;
/** Lines of the screen that are shown when there is no prompt to be seen on it. */
const TAIL_LINES = 12;

export const STALE_PROMPT_COPY = "The prompt changed. Check it and answer again.";
export const ANSWERED_COPY = "This question was answered already.";
export const UNREAD_COPY = "The screen cannot be read. Answer in the terminal.";
export const UNSEEN_COPY = "No question is seen on the screen. Answer in the terminal.";
export const CUT_COPY = "The question does not fit on the screen. Answer in the terminal.";
export const ABRIDGED_COPY = "Only a part of the command is shown. Approve it in the terminal, or refuse it here.";
export const JUST_TYPED_COPY = "The terminal got a key a moment ago. Check the question and answer again.";
export const SENT_COPY = "Answer sent.";
export const LATE_COPY = "Answer sent. The agent has not reported back yet.";

/** Where the screen can show by now what it did not: the way back to the keys is to read it again. */
const LOOK_AGAIN: ReadonlySet<string> = new Set([UNSEEN_COPY, CUT_COPY, ABRIDGED_COPY]);
export const LOOK_LABEL = "Look again";

const REFUSED: Readonly<Record<string, string | undefined>> = {
  [PROMPT_CHANGED_TYPE]: STALE_PROMPT_COPY,
  [PROMPT_ANSWERED_TYPE]: ANSWERED_COPY,
  [PROMPT_ABRIDGED_TYPE]: ABRIDGED_COPY,
  [JUST_TYPED_TYPE]: JUST_TYPED_COPY,
  [SCREEN_UNREAD_TYPE]: UNREAD_COPY,
};

interface Shot {
  /** The question it was read for. */
  key: string;
  /** Null: no whole prompt was found on the screen. */
  prompt: TermPrompt | null;
  /** One is there, and not all of it. */
  cut: boolean;
  tail: string[];
  failed: boolean;
}

/** The screen of terminal `id`, read since question `key` was seen; null until then. */
function useAskedScreen(id: string, key: string, on: boolean): { shot: Shot | null; again: () => void } {
  const [shot, setShot] = useState<Shot | null>(null);
  const [round, setRound] = useState(0);
  const again = useCallback(() => setRound((n) => n + 1), []);
  useEffect(() => {
    if (!on) return;
    const stop = new AbortController();
    let started = 0;
    let shown = 0;
    const read = async (): Promise<void> => {
      started += 1;
      const nth = started;
      let next: Shot;
      try {
        const { text, prompt, promptCut } = await readTermScreen(id, stop.signal);
        const tail = screenTail(text, TAIL_LINES, SHOWN_COLS + 1);
        next = { key, prompt: prompt ?? null, cut: promptCut === true, tail, failed: false };
      } catch {
        next = { key, prompt: null, cut: false, tail: [], failed: true };
      }
      // A slow first read never replaces the second.
      if (stop.signal.aborted || nth < shown) return;
      shown = nth;
      setShot(next);
    };
    void read();
    const timer = window.setTimeout(() => void read(), SCREEN_AGAIN_MS);
    return () => {
      stop.abort();
      window.clearTimeout(timer);
    };
  }, [id, key, on, round]);
  return { shot: shot !== null && shot.key === key ? shot : null, again };
}

export interface Answer {
  plan: ChoicePlan;
  /** The keys on offer, each named with its option where the prompt says it. */
  keys: ChoiceButton[];
  /** The same for the ones behind the 5-9 disclosure. */
  more: ChoiceButton[];
  /** The reported options as text, while they are what is asked. */
  options: string[];
  /** How the options are answered; "" where there is nothing to say, or no key. */
  how: string;
  /** The prompt, or else the end of the screen, as it is shown. */
  lines: string[];
  /** `lines` are the prompt, all of it. */
  whole: boolean;
  /** No key counts now. */
  off: boolean;
  reading: boolean;
  /** An answer is on its way, or was given. */
  busy: boolean;
  /** What there is to say beside the keys; "" for nothing. */
  note: string;
  /** Read the screen once more, where it may show by now what it did not; null where that is not on offer. */
  look: (() => void) | null;
  press: (b: ChoiceButton) => void;
}

interface Given {
  key: string;
  token: string;
  /** The prompt it answered, as it was shown. */
  said: string[];
  abridged: boolean;
}

export function useAnswer(drive: Drive, { live, key }: Asking, onSent?: () => void): Answer {
  const qc = useContext(QueryClientContext);
  const plan = choiceKeysFor(drive.harness, live.request);
  const { shot, again } = useAskedScreen(drive.termId, key, plan.mode === "keys");
  const [sending, setSending] = useState(false);
  const [given, setGiven] = useState<Given | null>(null);
  const [late, setLate] = useState<Given | null>(null);
  const [free, setFree] = useState<Given | null>(null);
  const inFlight = useRef(false);

  const prompt = shot?.prompt ?? null;
  const reading = plan.mode === "keys" && shot === null;
  const answered = given !== null && given.key === key && (prompt === null || (prompt.token === given.token && free !== given));
  const off = sending || answered || prompt === null;
  // An answered prompt leaves the screen before its keys go: they stay the ones they were.
  const left = prompt === null && answered ? given : null;
  const said = prompt !== null ? shownLines(prompt.lines) : (left?.said ?? []);
  const abridged = (prompt ?? left)?.abridged ?? false;

  // Whatever is pressable here moved: this panel appears, shows another prompt, or goes.
  const face = `${key}|${reading ? "" : (prompt?.token ?? "none")}`;
  useLayoutEffect(() => {
    targetsMoved();
    return targetsMoved;
  }, [face]);

  useEffect(() => {
    if (!answered) return;
    const slow = window.setTimeout(() => setLate(given), ANSWER_LATE_MS);
    const over = window.setTimeout(() => {
      setFree(given);
      again();
    }, ANSWER_FREE_MS);
    return () => {
      window.clearTimeout(slow);
      window.clearTimeout(over);
    };
  }, [answered, given, again]);

  const send = async (b: ChoiceButton): Promise<void> => {
    const moves = movesOnly(b);
    if (inFlight.current || off || prompt === null || (!moves && !targetsSettled())) return;
    inFlight.current = true;
    setSending(true);
    try {
      const r = await sendKeys(drive, b.seq, moves ? undefined : prompt.token);
      if (r.kind === "sent") {
        if (!moves) setGiven({ key, token: prompt.token, said, abridged });
        onSent?.();
        again();
      }
    } catch (e: unknown) {
      const refused = e instanceof DriveError && e.type !== null ? REFUSED[e.type] : undefined;
      if (refused !== undefined) {
        // Nothing went. Show what is asked now, if anything is.
        again();
        void qc?.invalidateQueries({ queryKey: LIVE_SESSIONS_KEY });
      }
      if (tellOnce(e)) toast.err(refused ?? (e instanceof DriveError ? e.detail : "Could not reach the terminal"));
    } finally {
      inFlight.current = false;
      setSending(false);
    }
  };

  let note = "";
  if (plan.mode === "readonly") note = plan.hint;
  else if (sending) note = "Sending\u2026";
  else if (answered) note = late === given ? LATE_COPY : SENT_COPY;
  else if (shot?.failed) note = UNREAD_COPY;
  else if (shot?.cut) note = CUT_COPY;
  else if (shot !== null && prompt === null) note = UNSEEN_COPY;
  else if (abridged) note = ABRIDGED_COPY;

  const offer = (keys: readonly ChoiceButton[]): ChoiceButton[] => {
    if (plan.mode !== "keys" || (prompt === null && !reading && !answered)) return [];
    // Until the screen is read nothing counts, and nothing is known of its options.
    const here = said.length === 0 ? [...keys] : withOptions(keys, said);
    return abridged ? here.filter(refuses) : here;
  };
  const keys = offer(answerKeys(plan, markedOption(said)));
  return {
    plan,
    keys,
    more: plan.mode === "keys" ? offer(plan.more) : [],
    options: optionsOf(plan.options, said),
    how: plan.mode === "keys" && keys.length > 0 ? (plan.how ?? "") : "",
    lines: prompt !== null ? said : shownLines(shot?.tail ?? []),
    whole: prompt !== null,
    off,
    reading,
    busy: sending || answered,
    note,
    look: LOOK_AGAIN.has(note) ? again : null,
    press: (b) => void send(b),
  };
}
