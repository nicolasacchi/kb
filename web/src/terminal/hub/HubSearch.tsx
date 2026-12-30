// SEARCH - one text, on the Terminals page: in the screens and the scroll-back of every terminal, and in
// the conversations of the past (`PastSearch.tsx`).
//
// It searches on Enter (or its button), never on a key: each search makes the host read every
// terminal. The two are asked together and are shown each as soon as it is there; one that fails says
// so under its own heading and takes nothing from the other. A new search ends the one before.
//
// The terminals' lines that hold the text are grouped by terminal, in the page's own order; each is a
// link that opens its terminal; on a desktop its Find starts with the text (`findOffer.ts`), spelled as
// the line spells it, because that Find tells upper from lower case and this search does not.
// The text and the lines are content: they live in this page's memory and nowhere else (no address, no
// storage, no query cache), and every line is a text node. What came of the last search stays there
// while a line's terminal or session is looked at: on the way back the next line is one click away.

import { useEffect, useRef, useState, type ReactElement } from "react";
import { Link, useLocation } from "react-router-dom";
import type { TermSearchReply } from "../../api/generated/TermSearchReply";
import { SEARCH_TEXT_MIN, searchPast, searchTerms } from "../../api/termSearch";
import { ERR_RUNNER_TOO_OLD } from "../files/filesApi";
import { offerFind } from "../findOffer";
import { dropFocusIntent } from "../focusIntent";
import { resultsEntry } from "../../lib/foundPlace";
import { DriveError } from "../phone/driveApi";
import { MatchedLine, matchIn } from "./MatchedLine";
import type { BusyPlace } from "./elsewhere";
import { pastFailure, PastSearch, type PastState } from "./PastSearch";
import { RunBadge } from "./RunBadge";
import { opensHere } from "./railModel";
import { SearchForm } from "./SearchForm";
import { buildHubUrl, FROM_HUB_STATE, parseHubUrl, type HubRow } from "./termHub";

type Search =
  | { k: "idle" }
  | { k: "short" }
  | { k: "running" }
  | { k: "stopped" }
  | { k: "failed"; why: string }
  | { k: "done"; reply: TermSearchReply };

/** The last search that brought something, until another one does or the field is emptied. */
interface Last {
  run: AbortController;
  text: string;
  /** What came of each half; null while nothing did. */
  open: Search | null;
  past: PastState | null;
  /** The entry of the browser's history it was last shown on. */
  entry: string;
}
let last: Last | null = null;

export function forgetSearch(): void {
  last = null;
}

/** The entry a page of terminals stands for: its own, or the one the arrow back of a found conversation names. */
export const searchEntry = (loc: { key: string; state: unknown }): string => resultsEntry(loc.state) ?? loc.key;

/** Whether the last search was shown on `entry`: whoever comes back to it finds it again. */
export const searchedOn = (entry: string): boolean => last !== null && last.entry === entry;

/** The field was closed: coming back does not open it again. What was found is there when it is opened. */
export function searchClosed(): void {
  if (last !== null) last.entry = "";
}

function keep(run: AbortController, entry: string, text: string, part: Partial<Pick<Last, "open" | "past">>): void {
  const held: Last = last !== null && last.run === run ? last : { run, text, open: null, past: null, entry };
  last = { ...held, ...part };
}

/** What is searched, as the field and the phone's button for it say it. */
export const SEARCH_LABEL = "Search terminals and past conversations";

const terminals = (n: number): string => (n === 1 ? "1 terminal" : `${n} terminals`);

/** Why a search gave no answer, in words. */
function failure(err: unknown): string {
  if (err instanceof DriveError) {
    if (err.type === ERR_RUNNER_TOO_OLD) return "Search is not supported by this kb-term. Update it on the host.";
    if (err.status === 409) return "Another search is running. Try again in a moment.";
  }
  return "The search did not work. Try again.";
}

/** The one line under the field. */
function note(search: Search): string {
  switch (search.k) {
    case "idle":
      return "";
    case "short":
      return `Type at least ${SEARCH_TEXT_MIN} characters.`;
    case "running":
      return "Searching…";
    case "stopped":
      return "The search in the open terminals stopped when you left this page. Search again.";
    case "failed":
      return search.why;
    case "done": {
      const { terms, skipped } = search.reply;
      const found = terms.length === 0 ? "Nothing found." : `Found in ${terminals(terms.length)}.`;
      return skipped === 0 ? found : `${found} Not finished: ${terminals(skipped)} not searched.`;
    }
  }
}

const place = (fromEnd: number): string =>
  fromEnd === 0 ? "last line" : fromEnd === 1 ? "1 line from the end" : `${fromEnd} lines from the end`;

const NOWHERE_ELSE: ReadonlyMap<string, BusyPlace> = new Map();

export function HubSearch({
  rows,
  busy = NOWHERE_ELSE,
  autoFocus = false,
}: {
  rows: readonly HubRow[];
  /** Where the sessions run that run in no terminal of their own. */
  busy?: ReadonlyMap<string, BusyPlace>;
  autoFocus?: boolean;
}): ReactElement {
  const [value, setValue] = useState(last?.text ?? "");
  /** The text the answers are for. */
  const [text, setText] = useState(last?.text ?? "");
  const [search, setSearch] = useState<Search>(last === null ? { k: "idle" } : (last.open ?? { k: "stopped" }));
  const [past, setPast] = useState<PastState>(last === null ? { k: "idle" } : (last.past ?? { k: "stopped" }));
  /** The running search: it ends both of its requests. */
  const request = useRef<AbortController | null>(null);
  useEffect(() => () => request.current?.abort(), []);
  const loc = useLocation();
  const entry = searchEntry(loc);
  // Another filter is another entry of the same page. After each answer too: the search can have begun on the one before.
  useEffect(() => {
    if (last !== null) last.entry = entry;
  }, [entry, search, past]);

  const submit = (): void => {
    // The host reads its terminals for one search at a time: a second Enter waits for that answer.
    if (search.k === "running") return;
    request.current?.abort();
    const asked = value.trim();
    if ([...asked].length < SEARCH_TEXT_MIN) {
      setSearch({ k: "short" });
      setPast({ k: "idle" });
      return;
    }
    const run = new AbortController();
    request.current = run;
    const openIs = (open: Search): void => {
      if (run.signal.aborted) return;
      keep(run, entry, asked, { open });
      setSearch(open);
    };
    const pastIs = (past: PastState): void => {
      if (run.signal.aborted) return;
      keep(run, entry, asked, { past });
      setPast(past);
    };
    setText(asked);
    setSearch({ k: "running" });
    setPast({ k: "running" });
    void searchTerms(asked, run.signal).then(
      (reply) => openIs({ k: "done", reply }),
      (err: unknown) => openIs({ k: "failed", why: failure(err) }),
    );
    void searchPast(asked, run.signal).then(
      (reply) => pastIs({ k: "done", reply }),
      (err: unknown) => pastIs({ k: "failed", why: pastFailure(err) }),
    );
  };

  // The launcher opens over the page as it is, with its filter.
  const { filter } = parseHubUrl(loc.pathname, loc.search);

  const at = new Map(rows.map((r, i) => [r.term.id, i]));
  const order = (id: string): number => at.get(id) ?? rows.length;
  const found = search.k === "done" ? [...search.reply.terms].sort((a, b) => order(a.id) - order(b.id)) : [];

  return (
    <div className="kb-hubfind" data-testid="hub-search">
      <SearchForm
        label={SEARCH_LABEL}
        testId="hub-search"
        value={value}
        autoFocus={autoFocus}
        onSubmit={submit}
        onChange={(next) => {
          setValue(next);
          if (next !== "") return;
          forgetSearch();
          if (search.k === "running") return;
          request.current?.abort();
          setSearch({ k: "idle" });
          setPast({ k: "idle" });
        }}
      />
      {search.k === "idle" || search.k === "short" ? null : <h2 className="kb-hubfind__group">Open terminals</h2>}
      <p className="kb-hubfind__note" role="status" data-testid="hub-search-note">
        {note(search)}
      </p>
      {found.map((t) => {
        // A terminal the list does not show (it was opened a moment ago) goes by its id.
        const row: HubRow | undefined = rows[order(t.id)];
        return (
          <section key={t.id} className="kb-hubfind__term" data-testid="hub-search-term" data-term={t.id}>
            <h3 className="kb-hubfind__name">
              <span className="kb-hubfind__title" dir="auto">
                {row?.title ?? t.id}
              </span>{" "}
              {row === undefined ? null : <RunBadge run={row.run} />}
            </h3>
            <ul className="kb-hubfind__hits">
              {t.hits.map((h) => {
                const at = matchIn(h.text, text);
                const spelled = at === null ? "" : h.text.slice(...at);
                return (
                  <li key={h.from_end}>
                    <Link
                      className="kb-hubfind__hit"
                      data-testid="hub-search-hit"
                      to={buildHubUrl({ id: t.id })}
                      state={FROM_HUB_STATE}
                      onClick={(e) => {
                        if (!opensHere(e) || e.altKey) return;
                        // The Find of the terminal that opens takes the keyboard, not the terminal.
                        dropFocusIntent();
                        offerFind(t.id, spelled || text);
                      }}
                    >
                      <MatchedLine line={h.text} at={at} />{" "}
                      <span className="kb-hubfind__at">{place(h.from_end)}</span>
                    </Link>
                  </li>
                );
              })}
            </ul>
            {t.more ? <p className="kb-hubfind__more">Older lines hold it too.</p> : null}
          </section>
        );
      })}
      <PastSearch state={past} text={text} rows={rows} busy={busy} filter={filter} entry={entry} />
    </div>
  );
}
