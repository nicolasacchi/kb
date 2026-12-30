// WAYS-BUTTON - what a press does. One press is one act: its id is made once and sent again when the person presses
// again after a failure, so nothing is born twice. The page of the terminal stays after going back; another way opens
// its new terminal as New session does.

import { useQueryClient, type QueryClient } from "@tanstack/react-query";
import { useCallback, useMemo, useRef } from "react";
import { useNavigate } from "react-router-dom";
import { fetchFullTurn, fetchSessionTurns } from "../../api/sessions";
import type { Turn } from "../../api/generated/Turn";
import type { TermRow } from "../../api/terms";
import { convTurnsKey } from "../../hooks/useConvTurns";
import { toast } from "../../lib/toast";
import { wayBody } from "../../lib/termLaunch";
import type { ConvTurnsValue } from "../convview/mergeTurns";
import { askFocus, type Press } from "../focusIntent";
import { afterStart } from "../groups/groupMoves";
import { withLook } from "../liveLook";
import { putOnPrompt } from "../quote/quote";
import { openTerminal, splitPage } from "../split/splitPage";
import { wayStepKey } from "./useWayStep";
import { forgetPress, pressText, rememberPress } from "./pressed";
import { goBack, openWay, pressId, returnTo } from "./waysApi";
import { messageText, type Pressed } from "./waysModel";

/** The message an act is at. */
export interface AtMessage {
  sid: string;
  /** Null: the end of the conversation. */
  turn: Turn | null;
  n?: number;
  /** What the conversation is called. */
  name?: string;
}

const press = (request: string, act: Pressed["act"], at: AtMessage): Pressed => ({
  request,
  act,
  from: at.sid,
  at: Math.floor(Date.now() / 1000),
  ...(at.turn === null ? {} : { turnId: at.turn.id, ordinal: at.turn.ordinal }),
  ...(at.n === undefined ? {} : { n: at.n }),
  ...(at.name ? { name: at.name } : {}),
});

const textOf = (at: AtMessage): string | undefined => (at.turn === null ? undefined : messageText(at.turn));

/** The whole text of a message: from the page, else from kb. Null: it is not there. */
async function readMessage(qc: QueryClient, from: string, turnId: string, ordinal: number | undefined): Promise<string | null> {
  const same = (t: Turn): boolean => t.id === turnId;
  const held = qc.getQueryData<ConvTurnsValue>(convTurnsKey(from))?.windows.flatMap((w) => w.turns).find(same);
  if (held !== undefined) return messageText(held);
  if (ordinal !== undefined) {
    const one = await fetchFullTurn(from, ordinal);
    if (one !== null && same(one)) return messageText(one);
  }
  const all = (await fetchSessionTurns(from, "all")).turns.find(same);
  return all === undefined ? null : messageText(all);
}

export interface WaysActs {
  /** Opens the new terminal. Throws `NoWay` with the reason. */
  tryWay(at: AtMessage, request: string, by: Press): Promise<void>;
  goBack(at: AtMessage & { turn: Turn }, request: string): Promise<void>;
  returnTo(sid: string, request: string): Promise<void>;
  put(from: string, turnId: string, mine: Pressed | null): Promise<void>;
  /** The first message was sent: this browser's line is over. */
  sent(request: string): void;
}

export function useWaysActs(termId: string, harness: string, row: TermRow | undefined): WaysActs {
  const qc = useQueryClient();
  const navigate = useNavigate();
  const rowRef = useRef(row);
  rowRef.current = row;

  const tryWay = useCallback(
    async (at: AtMessage, request: string, by: Press): Promise<void> => {
      const r = await openWay(withLook(wayBody(harness, at.sid, at.turn?.id ?? null, request, { cwd: rowRef.current?.cwd, renderer: rowRef.current?.renderer })));
      rememberPress(r.id, press(request, "way", at), textOf(at));
      afterStart(r.id, undefined, r);
      void qc.invalidateQueries({ queryKey: ["terms"] });
      const page = splitPage();
      if (page === null || page.active === termId || !page.ids.includes(termId)) askFocus(r.id, by);
      openTerminal(navigate, r.id, { state: { launched: { id: r.id, harness } } }, termId);
    },
    [harness, navigate, qc, termId],
  );

  const back = useCallback(
    async (at: AtMessage & { turn: Turn }, request: string): Promise<void> => {
      const step = await goBack(termId, at.sid, at.turn.id, request);
      rememberPress(termId, press(request, "back", at), textOf(at));
      qc.setQueryData(wayStepKey(termId), step);
      void qc.invalidateQueries({ queryKey: ["terms"] });
    },
    [qc, termId],
  );

  const to = useCallback(
    async (sid: string, request: string): Promise<void> => {
      const step = await returnTo(termId, sid, request);
      rememberPress(termId, press(request, "return", { sid: step.from_session_id, turn: null }));
      qc.setQueryData(wayStepKey(termId), step);
      void qc.invalidateQueries({ queryKey: ["terms"] });
    },
    [qc, termId],
  );

  const reading = useRef(false);
  const put = useCallback(
    async (from: string, turnId: string, mine: Pressed | null): Promise<void> => {
      if (reading.current) return;
      reading.current = true;
      try {
        const text = (mine === null ? undefined : pressText(mine.request)) ?? (await readMessage(qc, from, turnId, mine?.ordinal));
        if (text === null) toast.err("kb does not have the text of that message.");
        else putOnPrompt(termId, harness, text);
      } catch {
        toast.err("kb could not read that message. Try again.");
      } finally {
        reading.current = false;
      }
    },
    [harness, qc, termId],
  );

  const sent = useCallback(
    (request: string): void => {
      forgetPress(termId, request);
      void qc.invalidateQueries({ queryKey: wayStepKey(termId) });
    },
    [qc, termId],
  );

  return useMemo(() => ({ tryWay, goBack: back, returnTo: to, put, sent }), [tryWay, back, to, put, sent]);
}

export { pressId };
