// RUNS - the SPA client of `/api/terms/{id}/runs`: the small terminals the commands of an answer run
// in. Every call carries the terminal intent header, same origin, no token; a non-2xx answer is a
// `DriveError` whose `detail` is the sentence to show. Commands and their output stay out of TanStack
// Query, of storage and of every log.

import { driveError, url } from "../terminal/phone/driveApi";
import type { TermRun } from "./generated/TermRun";
import type { TermRunClosed } from "./generated/TermRunClosed";
import type { TermRunGo } from "./generated/TermRunGo";
import type { TermRunPrograms } from "./generated/TermRunPrograms";
import type { TermRuns } from "./generated/TermRuns";
import type { TermRunSize } from "./generated/TermRunSize";
import type { TermRunStart } from "./generated/TermRunStart";
import type { TermRunText } from "./generated/TermRunText";
import { TERMINAL_INTENT_HEADER, TERMINAL_INTENT_VALUE } from "./terms";

async function call<T>(termId: string, path: string, body?: object, signal?: AbortSignal): Promise<T> {
  const res = await fetch(url(termId, `runs${path}`), {
    ...(body === undefined ? {} : { method: "POST", body: JSON.stringify(body) }),
    headers: {
      Accept: "application/json",
      ...(body === undefined ? {} : { "Content-Type": "application/json" }),
      [TERMINAL_INTENT_HEADER]: TERMINAL_INTENT_VALUE,
    },
    cache: "no-store",
    signal,
  });
  if (!res.ok) throw await driveError(res);
  return (await res.json()) as T;
}

const at = (run: string, op: string): string => `/${encodeURIComponent(run)}/${op}`;

/** Most names one lookup takes. */
export const PROGRAM_NAMES_MAX = 64;

export const listTermRuns = (termId: string): Promise<TermRuns> => call(termId, "");
/** The names are words of an answer: in the body, since a proxy writes addresses into its log. */
export const findPrograms = (termId: string, names: readonly string[]): Promise<TermRunPrograms> =>
  call(termId, "/programs", { names });
export const startTermRun = (termId: string, start: TermRunStart): Promise<TermRun> => call(termId, "", start);
export const goTermRun = (termId: string, run: string, go: TermRunGo): Promise<TermRun> => call(termId, at(run, "go"), go);
export const stopTermRun = (termId: string, run: string): Promise<TermRun> => call(termId, at(run, "stop"), {});
export const closeTermRun = (termId: string, run: string): Promise<TermRunClosed> => call(termId, at(run, "close"), {});
export const sizeTermRun = (termId: string, run: string, size: TermRunSize): Promise<object> => call(termId, at(run, "size"), size);
export const readTermRun = (termId: string, run: string): Promise<TermRunText> => call(termId, at(run, "text"));
export const mintRunTicket = (termId: string, run: string, signal?: AbortSignal): Promise<{ ticket: string }> =>
  call(termId, at(run, "ticket"), {}, signal);
