// SEARCH - one text in the screens and the scroll-back of every terminal, on the Terminals page.
//
// It searches on Enter (or its button), never on a key: each search makes the host read every
// terminal. The lines that hold the text are grouped by terminal, in the page's own order; each is a
// link that opens its terminal; on a desktop its Find starts with the text (`findOffer.ts`), spelled as
// the line spells it, because that Find tells upper from lower case and this search does not.
// The text and the lines are a terminal's content: they live in this page's memory and nowhere else
// (no address, no storage, no query cache), and every line is a text node. The last answer stays there
// while a line's terminal is looked at: on the way back the next line is one click away.

import { useEffect, useRef, useState, type FormEvent, type ReactElement } from "react";
import { Link } from "react-router-dom";
import { Icon } from "@kb/ui/icons";
import type { TermSearchReply } from "../../api/generated/TermSearchReply";
import { SEARCH_TEXT_MAX, SEARCH_TEXT_MIN, searchTerms } from "../../api/termSearch";
import { ERR_RUNNER_TOO_OLD } from "../files/filesApi";
import { offerFind } from "../findOffer";
import { dropFocusIntent } from "../focusIntent";
import { DriveError } from "../phone/driveApi";
import { RunBadge } from "./RunBadge";
import { opensHere } from "./railModel";
import { buildHubUrl, FROM_HUB_STATE, type HubRow } from "./termHub";
import "./hubSearch.css";

type Search =
  | { k: "idle" }
  | { k: "short" }
  | { k: "running" }
  | { k: "failed"; why: string }
  | { k: "done"; text: string; reply: TermSearchReply };

/** The last answer, until another one or an emptied field. */
let last: Extract<Search, { k: "done" }> | null = null;

export function forgetSearch(): void {
  last = null;
}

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
    case "failed":
      return search.why;
    case "done": {
      const { terms, skipped } = search.reply;
      const found = terms.length === 0 ? "Nothing found." : `Found in ${terminals(terms.length)}.`;
      return skipped === 0 ? found : `${found} Not finished: ${terminals(skipped)} not searched.`;
    }
  }
}

/**
 * Where `line` first holds `text`, compared as the host does (character by character, upper and lower case
 * alike), or null. A character can be longer in lower case, so every place in the lower-case line keeps the
 * place of its character.
 */
function matchIn(line: string, text: string): readonly [number, number] | null {
  const places: number[] = [];
  let lower = "";
  let at = 0;
  for (const c of line) {
    const l = c.toLowerCase();
    for (let i = 0; i < l.length; i += 1) places.push(at);
    lower += l;
    at += c.length;
  }
  places.push(at);
  const needle = Array.from(text, (c) => c.toLowerCase()).join("");
  const from = lower.indexOf(needle);
  if (from === -1) return null;
  let to = from + needle.length;
  // The match ends with a whole character.
  while (to < lower.length && places[to] === places[to - 1]) to += 1;
  return [places[from], places[to]];
}

const place = (fromEnd: number): string =>
  fromEnd === 0 ? "last line" : fromEnd === 1 ? "1 line from the end" : `${fromEnd} lines from the end`;

export function HubSearch({ rows, autoFocus = false }: { rows: readonly HubRow[]; autoFocus?: boolean }): ReactElement {
  const [value, setValue] = useState(last?.text ?? "");
  const [search, setSearch] = useState<Search>(last ?? { k: "idle" });
  const request = useRef<AbortController | null>(null);
  useEffect(() => () => request.current?.abort(), []);

  const submit = (e: FormEvent): void => {
    e.preventDefault();
    // The host runs one search at a time: a second Enter waits for the first answer.
    if (search.k === "running") return;
    const text = value.trim();
    if ([...text].length < SEARCH_TEXT_MIN) {
      setSearch({ k: "short" });
      return;
    }
    const ctl = new AbortController();
    request.current = ctl;
    setSearch({ k: "running" });
    void searchTerms(text, ctl.signal).then(
      (reply) => {
        if (ctl.signal.aborted) return;
        last = { k: "done", text, reply };
        setSearch(last);
      },
      (err: unknown) => {
        if (!ctl.signal.aborted) setSearch({ k: "failed", why: failure(err) });
      },
    );
  };

  const at = new Map(rows.map((r, i) => [r.term.id, i]));
  const order = (id: string): number => at.get(id) ?? rows.length;
  const found = search.k === "done" ? [...search.reply.terms].sort((a, b) => order(a.id) - order(b.id)) : [];
  const text = search.k === "done" ? search.text : "";

  return (
    <div className="kb-hubfind" data-testid="hub-search">
      <form className="kb-hubfind__form" role="search" aria-label="Search in all terminals" onSubmit={submit}>
        <input
          type="search"
          className="kb-hubfind__input"
          data-testid="hub-search-input"
          aria-label="Search in all terminals"
          placeholder="Search in all terminals"
          value={value}
          maxLength={SEARCH_TEXT_MAX}
          autoFocus={autoFocus}
          autoComplete="off"
          autoCapitalize="off"
          autoCorrect="off"
          spellCheck={false}
          enterKeyHint="search"
          onChange={(e) => {
            setValue(e.target.value);
            if (e.target.value !== "") return;
            forgetSearch();
            if (search.k !== "running") setSearch({ k: "idle" });
          }}
        />
        <button type="submit" className="kb-hubfind__go" data-testid="hub-search-go">
          <Icon.Search aria-hidden="true" />
          <span>Search</span>
        </button>
      </form>
      <p className="kb-hubfind__note" role="status" data-testid="hub-search-note">
        {note(search)}
      </p>
      {found.map((t) => {
        // A terminal the list does not show (it was opened a moment ago) goes by its id.
        const row: HubRow | undefined = rows[order(t.id)];
        return (
          <section key={t.id} className="kb-hubfind__term" data-testid="hub-search-term" data-term={t.id}>
            <h2 className="kb-hubfind__name">
              <span className="kb-hubfind__title" dir="auto">
                {row?.title ?? t.id}
              </span>{" "}
              {row === undefined ? null : <RunBadge run={row.run} />}
            </h2>
            <ul className="kb-hubfind__hits">
              {t.hits.map((h) => {
                const [from, to] = matchIn(h.text, text) ?? [0, 0];
                const spelled = h.text.slice(from, to);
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
                      <span className="kb-hubfind__line">
                        {h.text.slice(0, from)}
                        {spelled === "" ? null : <mark className="kb-hubfind__mark">{spelled}</mark>}
                        {h.text.slice(to)}
                      </span>{" "}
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
    </div>
  );
}
