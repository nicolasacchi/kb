// Whether the terminal runs: one that does not has no runner to ask for its folder or its uploads.

import type { TermRow } from "../../api/terms";
import { isOpen } from "../termRow";
import { useTerms } from "../useTerms";

export interface Running {
  running: boolean;
  /** Every terminal, for their names; null while they are not known. */
  terms: readonly TermRow[] | null;
}

export function useRunning(termId: string): Running {
  const { terms, isLoading, isError } = useTerms();
  // One that is not in the list, or a list that is not there, says nothing: it is taken as running.
  const row = terms.find((t) => t.id === termId);
  return { running: row === undefined || isOpen(row), terms: isLoading || (isError && terms.length === 0) ? null : terms };
}

/** Said once, where something is off because of it. */
export const ENDED_ADD = "This terminal has ended. Resume it to add files.";
export const ENDED_PROMPT = "This terminal has ended. Resume it to put files on the prompt.";
export const ENDED_OPEN = "Can be opened after Resume";
