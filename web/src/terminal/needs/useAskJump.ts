// ASKBAR - the one way from "needs you" to the question: the bar of a terminal, the bars of both panes of a split and
// the mini rail all go through here. A press first asks whether the agent still asks (`agentAsks`: the live row, and
// the screen where the row can be old). When it does, the keyboard goes to the terminal, or the Conversation tab
// opens on the turn that asks. When it does not, nothing opens: "Already answered" is said once. A check that takes
// longer than a second does not hold the person up: the terminal is where the answer is, so it is shown.

import { useEffect, useRef, useState, type MouseEvent } from "react";
import { useQueryClient, type QueryClient } from "@tanstack/react-query";
import { useNavigate } from "react-router-dom";
import type { RequestKind } from "../../api/generated/RequestKind";
import type { LiveStatusRow } from "../../api/sessions";
import { readBoardAsk } from "../../hooks/useDispatch";
import { rowRequest } from "../../lib/liveRowWire";
import { boardHref } from "../../lib/dispatchBoard";
import { LIVE_SESSIONS_KEY } from "../../lib/liveSessionsKey";
import { toast } from "../../lib/toast";
import { agentAsks } from "../attach/attach";
import { askFocus, pressOf, type Press } from "../focusIntent";
import { ALREADY_ANSWERED, rowAsks } from "./askFacts";

/** A check that takes longer than this is not waited for. */
export const CHECK_WAIT_MS = 1_000;

/** `terminal`: the keyboard goes there. `conversation`: the turn that asks. `board`: its card on Dispatch. `none`: only the check. */
export type AskPlace = "terminal" | "conversation" | "board" | "none";

export interface AskJump {
  /** The place that is on its way; null while nothing is. */
  busy: AskPlace | null;
  /** Runs `then` (default: go to `place`) if the question still stands. */
  go: (e: MouseEvent, place: AskPlace, then?: () => void) => void;
}

export interface AskJumpOpts {
  termId: string;
  sid: string;
  /** The act on the Dispatch board that the button for it names. */
  boardAct?: string | null;
  /** The keyboard stays where it is on a phone. */
  phone: boolean;
  /** Opens the Conversation tab of this terminal on the turn that asks. */
  toConversation: () => void;
  /** The terminal is about to be shown (a split makes its pane the active one). */
  onTerminal?: () => void;
  /** The question was answered: the caller takes it off the page. */
  onAnswered?: () => void;
}

function within<T>(p: Promise<T>, late: T): Promise<T> {
  return new Promise((resolve) => {
    const timer = window.setTimeout(() => resolve(late), CHECK_WAIT_MS);
    const done = (v: T): void => {
      window.clearTimeout(timer);
      resolve(v);
    };
    p.then(done, () => done(late));
  });
}

/** Whether session `sid` in terminal `termId` still asks. What cannot be known counts as yes. */
export async function stillAsks(qc: QueryClient, termId: string, sid: string): Promise<boolean> {
  const rows = qc.getQueryData<LiveStatusRow[]>(LIVE_SESSIONS_KEY);
  if (rows === undefined) return true;
  const row = rows.find((r) => r.session_id === sid);
  if (!rowAsks(row)) return false;
  // `agentAsks` finds the row by its terminal: a row that names none cannot be asked about.
  if (row.term !== termId) return true;
  return within(agentAsks(qc, termId), true);
}

function askedKind(qc: QueryClient, sid: string): RequestKind | undefined {
  const row = qc.getQueryData<LiveStatusRow[]>(LIVE_SESSIONS_KEY)?.find((r) => r.session_id === sid);
  return row === undefined ? undefined : rowRequest(row)?.kind;
}

/** The keyboard leaves the control for the terminal; after a finger's press it only leaves. */
export function keyboardToTerminal(termId: string, press: Press): void {
  askFocus(termId, press);
  const at = document.activeElement;
  if (press.touch && at instanceof HTMLElement && at === press.from) at.blur();
}

export function useAskJump(opts: AskJumpOpts): AskJump {
  const qc = useQueryClient();
  const navigate = useNavigate();
  const [busy, setBusy] = useState<AskPlace | null>(null);
  const running = useRef(false);
  const latest = useRef(opts);
  latest.current = opts;
  const here = useRef(true);
  useEffect(() => {
    here.current = true;
    return () => {
      here.current = false;
    };
  }, []);

  const run = async (press: Press, place: AskPlace, then: (() => void) | undefined): Promise<void> => {
    // `onAnswered` is about the question that was pressed: another one may be on the page when the check ends.
    const { termId, sid, boardAct = null, onAnswered } = latest.current;
    const gone = (): boolean => latest.current.termId !== termId || latest.current.sid !== sid;
    const act = place === "board" ? await within(readBoardAsk(qc, sid, askedKind(qc, sid)), boardAct) : null;
    if (act !== null) {
      if (here.current && !gone()) navigate(boardHref({ act }));
      return;
    }
    const asks = await stillAsks(qc, termId, sid);
    // Another terminal was opened meanwhile: this press is over.
    if (gone()) return;
    const { phone, toConversation, onTerminal } = latest.current;
    if (!asks) {
      toast.info(ALREADY_ANSWERED);
      void qc.invalidateQueries({ queryKey: LIVE_SESSIONS_KEY });
      if (!phone) keyboardToTerminal(termId, press);
      onAnswered?.();
      return;
    }
    // The bar went while the check ran, and took its question along.
    if (!here.current) return;
    if (then !== undefined) then();
    else if (place === "conversation") toConversation();
    else if (place !== "none") {
      onTerminal?.();
      if (!phone) keyboardToTerminal(termId, press);
    }
  };

  const go = (e: MouseEvent, place: AskPlace, then?: () => void): void => {
    if (running.current) return;
    running.current = true;
    setBusy(place);
    void run(pressOf(e), place, then).finally(() => {
      running.current = false;
      if (here.current) setBusy(null);
    });
  };
  return { busy, go };
}
