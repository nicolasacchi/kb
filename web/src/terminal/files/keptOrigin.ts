// Where a kept file came from, in one quiet line. The first rule that fits is the answer. Pure.

import type { KeptFile } from "../../api/generated/KeptFile";
import type { TermRow } from "../../api/terms";
import { termLabel } from "../termRow";

/** A daemon from before the session was kept with the file does not say it. */
export type KeptRow = KeptFile & { session_id?: string };

export interface Here {
  termId: string;
  sid?: string;
  /** `sid` is only a guess: no file is said to be this session's. */
  presumed?: boolean;
  /** Null while the terminals are not known. */
  terms: readonly TermRow[] | null;
}

export interface KeptOrigin {
  from: string;
  /** Another session, to be opened. */
  session: string | null;
}

/** What the OS share sheet writes instead of a terminal. */
const SHARED = "share";

export function keptOrigin(f: Pick<KeptRow, "term_id" | "session_id">, here: Here): KeptOrigin {
  const sid = typeof f.session_id === "string" && f.session_id !== "" ? f.session_id : null;
  const ours = sid !== null && here.presumed !== true && sid === here.sid;
  return { from: ours ? "This session" : fromTerminal(f.term_id, here), session: ours ? null : sid };
}

function fromTerminal(id: string | null, { termId, terms }: Here): string {
  if (id === termId) return "This terminal";
  if (id === SHARED) return "Shared from the phone";
  if (terms === null) return "Another terminal";
  const row = terms.find((t) => t.id === id);
  return row === undefined ? "An ended terminal" : termLabel(row);
}
