// The search field of the Worklog: one text, over the conversations of the past. A caller with terminals asks what
// the Terminals page asks (every saved line is read); any other caller asks the search over the saved sessions, and for
// those that have these words in the name a person gave them.
//
// It asks on Enter, and once by itself for a `?q=` in the address. The typed text and what was found stay in this
// page's memory, by the entry of the browser's history they belong to: Back from a found conversation has them again,
// the browser's and the arrow of that page (it names the entry), and no address, storage or cache ever does.

import { useCallback, useEffect, useRef, useState } from "react";
import type { RecollectSessionOut } from "../../api/generated/RecollectSessionOut";
import { fetchSessionRecollect, fetchSessionsPage } from "../../api/sessions";
import { SEARCH_TEXT_MIN, searchPast } from "../../api/termSearch";
import { pastFailure, type PastState } from "../../terminal/hub/PastSearch";

/** What a saved session is shown with. */
export type SavedSession = Pick<
  RecollectSessionOut,
  "session_id" | "kb" | "display_name" | "started_at" | "harness" | "project" | "summary" | "outcome" | "origin" | "ways"
>;

export type Found =
  | PastState
  | { k: "short" }
  /** The answer for a caller without terminals. */
  | { k: "saved"; sessions: SavedSession[]; partial: boolean };

const IDLE: Found = { k: "idle" };

/** How many a caller without terminals gets. */
const SAVED_LIMIT = 20;
/** How many that have the words in a name, a folder or the first request are looked through for given names. */
const NAMED_LIMIT = 200;
const SAVED_FAILED = "The search in past conversations did not work. Try again.";

interface Held {
  /** `location.key`, or the one that the way back named. */
  entry: string;
  value: string;
  text: string;
  found: Found;
}
let held: Held | null = null;

export function forgetWorklogSearch(): void {
  held = null;
}

/** The saved sessions the words are of: those a person named so first, each once. */
async function searchSaved(text: string, signal: AbortSignal): Promise<Found> {
  // The names are a second look: without them, or with more to look through, the search still answers, and says that it
  // is not finished.
  const names = fetchSessionsPage({ q: text, limit: NAMED_LIMIT }, signal).then(
    (r) => ({ named: (r.sessions ?? []).filter((s) => s.given_name !== undefined), all: r.next_cursor == null }),
    () => ({ named: [], all: false }),
  );
  const about = await fetchSessionRecollect(text, { limit: SAVED_LIMIT }, signal);
  const { named, all } = await names;
  // The other ways of a row of the list are links without a text: only the search says which of them were found too.
  const first: SavedSession[] = named.map(({ ways: _, ...row }) => row);
  const known = new Set(first.map((s) => s.session_id));
  return {
    k: "saved",
    sessions: [...first, ...about.sessions.filter((s) => !known.has(s.session_id))],
    partial: (about.degraded ?? []).length > 0 || !all,
  };
}

const heldFor = (entry: string): Held | null => (held !== null && held.entry === entry ? held : null);

const long = (text: string): boolean => [...text].length >= SEARCH_TEXT_MIN;

export interface WorklogSearchState {
  value: string;
  /** The text the answer is for. */
  text: string;
  found: Found;
  type: (value: string) => void;
  submit: () => void;
}

/** `admitted`: null while nobody knows who asks; nothing is asked until then. */
export function useWorklogSearch(entry: string, q: string, admitted: boolean | null): WorklogSearchState {
  const [value, setValue] = useState(() => heldFor(entry)?.value ?? q);
  const [text, setText] = useState(() => heldFor(entry)?.text ?? "");
  const [found, setFound] = useState<Found>(() => heldFor(entry)?.found ?? IDLE);
  const request = useRef<AbortController | null>(null);
  /** Sent before it was known who asks. */
  const waiting = useRef<string | null>(null);
  // Other days, or another project: that page has its own search, or none.
  const [at, setAt] = useState(entry);
  if (at !== entry) {
    const kept = heldFor(entry);
    setAt(entry);
    setValue(kept?.value ?? q);
    setText(kept?.text ?? "");
    setFound(kept?.found ?? IDLE);
  }

  const show = useCallback(
    (next: { value: string; text: string; found: Found }) => {
      // A search that ends with the page has no answer to keep: it is asked again.
      held = next.found.k === "running" ? null : { entry, ...next };
      setText(next.text);
      setFound(next.found);
    },
    [entry],
  );

  const ask = useCallback(
    (raw: string) => {
      request.current?.abort();
      const asked = raw.trim();
      if (!long(asked)) {
        show({ value: raw, text: "", found: { k: "short" } });
        return;
      }
      const run = new AbortController();
      request.current = run;
      const is = (f: Found): void => {
        if (!run.signal.aborted) show({ value: raw, text: asked, found: f });
      };
      is({ k: "running" });
      if (admitted === true) {
        void searchPast(asked, run.signal).then(
          (reply) => is({ k: "done", reply }),
          (err: unknown) => is({ k: "failed", why: pastFailure(err) }),
        );
      } else {
        void searchSaved(asked, run.signal).then(
          is,
          () => is({ k: "failed", why: SAVED_FAILED }),
        );
      }
    },
    [admitted, show],
  );

  // The words of the address are asked for once, as soon as it is known who asks.
  useEffect(() => {
    if (admitted === null) return;
    const words = waiting.current ?? (heldFor(entry) === null && q.trim() !== "" ? q : null);
    waiting.current = null;
    if (words !== null) ask(words);
    return () => request.current?.abort();
    // eslint-disable-next-line react-hooks/exhaustive-deps -- once for each page, not whenever `ask` is a new one.
  }, [admitted, entry]);

  return {
    value,
    text,
    found,
    type: (next) => {
      setValue(next);
      if (next !== "") return;
      waiting.current = null;
      request.current?.abort();
      show({ value: "", text: "", found: IDLE });
    },
    submit: () => {
      if (admitted === null) waiting.current = value;
      else ask(value);
    },
  };
}
