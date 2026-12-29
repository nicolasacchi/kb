// Which of its two views a terminal's pane shows: the terminal, or its conversation alone. Only this decides, so
// nothing of a terminal exists (no engine, no ticket, no connection) before `view` says "terminal".
//
// A terminal opens as its conversation when the operator wants that (`openAs.ts`), a verified session is bound to
// it, and that session has something to show. Whether it has is asked first, and the pane says "Loading terminal"
// until it is known: whichever view comes then is the right one. No answer within `ASK_MS` is a no. What decided
// the first view is not looked at again: a session that is bound later moves nothing on the page.
//
// It is asked with the read the view starts with, so an answer costs no request more. A session with no capture
// yet (its first turn) is asked from the terminal tier's live tail.

import { useCallback, useEffect, useLayoutEffect, useState, useTransition, type ComponentType } from "react";
import type { TermRow } from "../../api/terms";
import { useConvTail } from "../../hooks/useConvTail";
import { useConvTurns } from "../../hooks/useConvTurns";
import { useLiveSessions } from "../../hooks/useLiveSessions";
import { toast } from "../../lib/toast";
import { rememberReader } from "../convview/readerMemory";
import { prepareTerminal } from "../enginePool";
import { askFocus } from "../focusIntent";
import { chooseView, conversationSession, useOpenAs, viewOf } from "../openAs";
import { prefetchTerminalPanel } from "../prefetchPanel";
import type { ConvPanelProps } from "./ConvPanel";

/** A conversation that has not answered by then is not waited for. */
export const ASK_MS = 4_000;

export const NOTHING_TO_SHOW = "There is no conversation to show yet.";
export const COULD_NOT_READ = "Could not read the conversation. Try again.";

type Panel = ComponentType<ConvPanelProps>;
/** The view's own chunk, held once it is here: a `lazy` would show its fallback in between. */
let loaded: Panel | null = null;

type Answer = "asking" | "yes" | "no" | "failed";

/** Whether the conversation of session `sid` has something to show. Asks only while `on`. */
function useToShow(termId: string, sid: string | undefined, on: boolean): Answer {
  const { value, query } = useConvTurns(on ? sid : undefined, { enabled: on });
  const bare = on && value !== undefined && value.total === 0;
  const tail = useConvTail(termId, sid ?? "", { open: bare && sid !== undefined, working: false, catchUp: true, ready: true, after: null }).result;
  const live = useLiveSessions();
  if (!on) return "asking";
  if (sid === undefined) return "no";
  if (value !== undefined && value.total > 0) return "yes";
  // The first failure counts, not the last retry: the terminal is there meanwhile.
  if (query.failureCount > 0) return "failed";
  if (!bare || tail === undefined) return "asking";
  if (tail.sessionId !== sid) return "no";
  if (tail.available) return tail.turns.length > 0 ? "yes" : "no";
  // omp writes no transcript before its first answer: the view shows that one as it is written.
  if (tail.reason !== "not-found") return "no";
  if (live.loading) return "asking";
  return live.rows.some((r) => r.session_id === sid && r.state === "working") ? "yes" : "no";
}

export interface OpenView {
  view: "asking" | "terminal" | "conversation";
  /** The conversation's panel while `view` is "conversation". */
  Panel: Panel | null;
  /** The terminal has a conversation that can stand for it. */
  offered: boolean;
  /** The terminal's Conversation icon goes back to the conversation alone: that is how it opens, or where it came from. */
  first: boolean;
  /** `why` is said to the reader. */
  showTerminal: (why?: string) => void;
  showConversation: () => void;
}

/** The keyboard is in this pane, or nowhere: the view that takes the other's place may have it. */
function keyboardHere(termId: string): boolean {
  const at = document.activeElement;
  return at === null || at === document.body || at.closest<HTMLElement>("[data-kb-pane]")?.dataset.kbPane === termId;
}

/** `launched`: started from this window just now, so its terminal comes first whatever is set (its first prompt goes there). */
export function useOpenView({ termId, row, launched }: { termId: string; row: TermRow | undefined; launched: boolean }): OpenView {
  const sid = conversationSession(row);
  const [view, setView] = useState<OpenView["view"]>(() => (!launched && viewOf(termId, row) === "conversation" ? "asking" : "terminal"));
  const [Loaded, setLoaded] = useState<Panel | null>(() => loaded);
  const [chunkFailed, setChunkFailed] = useState(false);
  const [late, setLate] = useState(false);
  /** The reader left the conversation for the terminal. */
  const [left, setLeft] = useState(false);
  /** Asked for from the terminal, which stays until the conversation can take its place. */
  const [wanted, setWanted] = useState(false);
  const openAs = useOpenAs();

  const asking = view === "asking" || wanted;
  const toShow = useToShow(termId, sid, asking);
  const known: Answer = toShow === "yes" && Loaded === null ? "asking" : toShow;
  const answer: Answer = known === "asking" && (chunkFailed || late) ? "failed" : known;

  useEffect(() => {
    if (!asking) return;
    let here = true;
    const timer = window.setTimeout(() => setLate(true), ASK_MS);
    if (loaded === null)
      void import("./ConvPanel").then(
        (m) => {
          loaded = m.ConvPanel;
          if (here) setLoaded(() => m.ConvPanel);
        },
        () => {
          if (here) setChunkFailed(true);
        },
      );
    return () => {
      here = false;
      window.clearTimeout(timer);
    };
  }, [asking]);

  // A layout effect: a conversation that is held already takes its place before anything else is painted.
  useLayoutEffect(() => {
    if (!asking || answer === "asking") return;
    // The next time it is asked for starts afresh.
    setWanted(false);
    setChunkFailed(false);
    setLate(false);
    if (answer !== "yes") {
      if (view === "asking") setView("terminal");
      else toast.info(answer === "no" ? NOTHING_TO_SHOW : COULD_NOT_READ);
      return;
    }
    if (view === "terminal") {
      chooseView(termId, "conversation");
      if (keyboardHere(termId)) askFocus(termId);
    }
    setView("conversation");
  }, [asking, answer, view, termId]);

  // "Show terminal" finds its code here. Nothing of a terminal is made or asked for.
  useEffect(() => {
    if (view !== "conversation") return;
    const timer = window.setTimeout(prefetchTerminalPanel, 500);
    return () => window.clearTimeout(timer);
  }, [view]);

  const [, startOpening] = useTransition();
  const showTerminal = useCallback(
    (why?: string): void => {
      chooseView(termId, "terminal");
      // Its ticket, or the wake of a kept one, need not wait for the panel's code. After the choice: before it
      // this terminal opens as its conversation, and nothing is made ready for that.
      prepareTerminal(termId);
      // The terminal itself was asked for, not the view over it that may have been open when it was left.
      rememberReader(termId, false);
      if (keyboardHere(termId)) askFocus(termId);
      setLeft(true);
      setWanted(false);
      // A transition: the conversation stays until the terminal's panel is here, instead of a blank pane.
      startOpening(() => setView("terminal"));
      if (why !== undefined) toast.info(why);
    },
    [termId],
  );
  const showConversation = useCallback((): void => setWanted(true), []);

  const offered = sid !== undefined;
  return { view, Panel: Loaded, offered, first: offered && (left || openAs === "conversation"), showTerminal, showConversation };
}
