// Synthetic rounds for the tests of the box, its buttons and its words. Imported by tests only.
import type { TermRestart } from "../../api/generated/TermRestart";
import type { TermRestartRound } from "../../api/generated/TermRestartRound";
import type { TermRestartRow } from "../../api/generated/TermRestartRow";
import type { TermRow } from "../../api/terms";
import { mkTerm } from "../hub/switchTestKit";
import type { WholeTermRow } from "../hub/termHub";
import { endedOf, resumeOf } from "../pause/pauseTestKit";

export const mkAt = (id: string, o: Partial<TermRestartRow> = {}): TermRestartRow => ({ id, step: "closed", went_on: false, go_on: false, ...o });

export const mkRound = (rows: TermRestartRow[], o: Partial<TermRestartRound> = {}): TermRestartRound => ({ logout: false, seen_unix: 1_000, low: false, rows, ...o });

export const mkSaid = (round: TermRestartRound | undefined, o: Partial<TermRestart> = {}): TermRestart => ({
  rev: 1,
  auto: false,
  alone: false,
  ...(round === undefined ? {} : { round }),
  ...o,
});

/** A terminal the restart closed, as the list has it. */
export const mkClosed = (id: string, o: Partial<WholeTermRow> = {}): TermRow =>
  mkTerm(id, { stale: true, session_id: null, ended: endedOf({ reason: "host_restart", by: "host", resume: resumeOf({ resume_sid: `s-${id}` }) }), ...o });
