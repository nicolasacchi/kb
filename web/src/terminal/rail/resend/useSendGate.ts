// The ONE gate for putting text into the terminal a rail sits beside: the prompt
// queue's Send and the Conversation tab's resend both ask here, so they refuse
// in the same cases with the same sentence. Reads the two shared lists
// (`["terms"]`, live-status) and applies the pure rule in resendModel.ts; it
// fetches nothing of its own.

import { useLiveSessions } from "../../../hooks/useLiveSessions";
import { useTerms } from "../../useTerms";
import { resendState, type ResendState } from "./resendModel";

export function useSendGate(args: {
  termId: string;
  sid: string | undefined;
  /** BINDFIX: the sid is a guess (session_hint). Its blocked flag never gates a send: the paste targets the terminal. */
  presumed?: boolean;
}): ResendState {
  const { termId, sid, presumed = false } = args;
  const { terms, isLoading } = useTerms();
  const { rows: live } = useLiveSessions();
  const row = terms.find((t) => t.id === termId);
  const blocked = sid && !presumed ? (live.find((r) => r.session_id === sid)?.blocked ?? false) : false;
  // A stale row (its holder does not answer) or one that carries an `ended` fact (paused, BPH-S3) takes a
  // paste no more than a dead pane does. A row that is not in the list (a failed read, a terminal not
  // listed yet) is unknown, never "not running".
  return resendState({
    termId,
    paneDead: row ? row.pane_dead || row.stale || row.ended !== undefined : null,
    blocked,
    loading: isLoading,
  });
}
