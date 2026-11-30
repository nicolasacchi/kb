// CONVPAGE/CONV2 — the controls of the Conversation rail header. Text only; no
// fetching here (the hook owns it). The header is two rows: ConvFilterRow
// (filters, Mine only, search toggle) and ConvMetaRow (one quiet meta line plus
// compact buttons); the search field, the live-capture hint and the status
// lines render only when relevant.

import { useEffect, useRef, type KeyboardEvent, type ReactElement } from "react";
import { Icon } from "@kb/ui/icons";
import { LOAD_ALL_CAP, RESET_MESSAGE } from "./convPages";
import { loadedCaption, type ConvFilter } from "./conversationRows";
import type { ConvPaging } from "./useConvPaging";

const FILTER_LABEL: Record<ConvFilter, string> = {
  all: "All",
  questions: "Questions",
  answers: "Answers",
  bookmarks: "Bookmarks",
};

/** Row 1: the radio filters (Bookmarks only when offered), Mine only, the search toggle. */
export function ConvFilterRow({
  filters,
  filter,
  onFilter,
  bookmarkCount,
  mine,
  onMine,
  searchOpen,
  onSearchToggle,
}: {
  filters: readonly ConvFilter[];
  filter: ConvFilter;
  onFilter: (f: ConvFilter) => void;
  bookmarkCount: number;
  mine: boolean;
  onMine: (v: boolean) => void;
  searchOpen: boolean;
  onSearchToggle: () => void;
}): ReactElement {
  return (
    <div className="kb-convrail__row1">
      <div className="kb-convrail__filters" role="radiogroup" aria-label="Filter turns">
        {filters.map((f) => (
          <button
            key={f}
            type="button"
            role="radio"
            aria-checked={filter === f}
            className={f === "bookmarks" ? "kb-convrail__filter kb-convrail__iconbtn" : "kb-convrail__filter"}
            data-testid={`conv-filter-${f}`}
            aria-label={f === "bookmarks" ? `Bookmarks (${bookmarkCount})` : undefined}
            title={f === "bookmarks" ? `Bookmarked turns (${bookmarkCount})` : undefined}
            onClick={() => onFilter(f)}
          >
            {f === "bookmarks" ? (
              <>
                <Icon.Star />
                {bookmarkCount > 0 ? <span className="kb-convrail__bmcount">{bookmarkCount}</span> : null}
              </>
            ) : (
              FILTER_LABEL[f]
            )}
          </button>
        ))}
      </div>
      <button
        type="button"
        className="kb-convrail__filter"
        data-testid="conv-filter-mine"
        aria-pressed={mine}
        aria-label="Mine only"
        title="Mine only: show prompts, hide answer excerpts"
        onClick={() => onMine(!mine)}
      >
        Mine
      </button>
      <button
        type="button"
        className="kb-convrail__filter kb-convrail__iconbtn"
        data-testid="conv-search-toggle"
        aria-expanded={searchOpen}
        aria-label="Search loaded turns"
        title="Search loaded turns"
        onClick={onSearchToggle}
      >
        <Icon.Search />
      </button>
    </div>
  );
}

/** Row 2: "N of M turns loaded · As of last capture, ..." and the compact Earlier / First / Latest buttons. */
export function ConvMetaRow({
  paging,
  fresh,
  onFirst,
  onLatest,
  bookmarkNav,
  hintOpen,
  onHintToggle,
}: {
  paging: ConvPaging;
  fresh: string;
  onFirst: () => void;
  onLatest: () => void;
  /** Present only when at least one bookmarked row is in the list. */
  bookmarkNav: { onStep: (dir: 1 | -1) => void } | null;
  hintOpen: boolean;
  onHintToggle: () => void;
}): ReactElement {
  const busy = paging.busy !== null;
  const loaded = loadedCaption(paging.loaded, paging.total);
  return (
    <div className="kb-convrail__row2" data-testid="conv-pager">
      <p className="kb-convrail__meta-line" title={`${loaded} · ${fresh}`}>
        <span data-testid="conv-loaded">{loaded}</span>
        <span aria-hidden="true"> · </span>
        <span data-testid="conv-fresh">{fresh}</span>
      </p>
      <div className="kb-convrail__pagerbtns">
        {bookmarkNav ? (
          <>
            <button
              type="button"
              className="kb-convrail__btn kb-convrail__iconbtn"
              data-testid="conv-bm-prev"
              aria-label="Previous bookmark"
              title="Previous bookmark"
              onClick={() => bookmarkNav.onStep(-1)}
            >
              <span className="kb-convrail__flip">
                <Icon.Chevron />
              </span>
              <Icon.Star />
            </button>
            <button
              type="button"
              className="kb-convrail__btn kb-convrail__iconbtn"
              data-testid="conv-bm-next"
              aria-label="Next bookmark"
              title="Next bookmark"
              onClick={() => bookmarkNav.onStep(1)}
            >
              <Icon.Star />
              <Icon.Chevron />
            </button>
          </>
        ) : null}
        {paging.allHeld ? null : (
          <button
            type="button"
            className="kb-convrail__btn"
            data-testid="conv-load-earlier"
            aria-label="Load earlier turns"
            title="Load earlier turns"
            disabled={busy}
            onClick={paging.loadEarlier}
          >
            Earlier
          </button>
        )}
        <button
          type="button"
          className="kb-convrail__btn"
          data-testid="conv-jump-first"
          aria-label="Jump to first"
          title="Jump to first turn"
          disabled={busy}
          onClick={onFirst}
        >
          First
        </button>
        <button
          type="button"
          className="kb-convrail__btn"
          data-testid="conv-jump-latest"
          aria-label="Jump to latest"
          title="Jump to latest turn"
          onClick={onLatest}
        >
          Latest
        </button>
        <button
          type="button"
          className="kb-convrail__btn kb-convrail__iconbtn"
          data-testid="conv-hint-toggle"
          aria-expanded={hintOpen}
          aria-label="About live capture"
          title="About live capture"
          onClick={onHintToggle}
        >
          i
        </button>
      </div>
    </div>
  );
}

/** Progress, reset and page-note lines: rendered only while present. */
export function ConvPagerNotes({ paging }: { paging: ConvPaging }): ReactElement | null {
  const busy = paging.busy !== null;
  if (!busy && !paging.reset && !paging.message) return null;
  return (
    <>
      {busy ? (
        <p className="kb-convrail__hint" data-testid="conv-progress" role="status">
          {paging.progress
            ? `Loading turns: ${paging.progress.loaded} of ${paging.progress.total} loaded`
            : "Loading turns"}{" "}
          <button type="button" className="kb-convrail__btn" data-testid="conv-cancel" onClick={paging.cancel}>
            Cancel
          </button>
        </p>
      ) : null}
      {paging.reset ? (
        <p className="kb-convrail__hint kb-convrail__hint--warn" data-testid="conv-reset" role="status">
          {RESET_MESSAGE}
        </p>
      ) : null}
      {paging.message ? (
        <p className="kb-convrail__hint kb-convrail__hint--warn" data-testid="conv-page-note" role="status">
          {paging.message}
        </p>
      ) : null}
    </>
  );
}

/** The expanded search field: mounted only while the toggle is on or a query is active. */
export function ConvSearchBar({
  paging,
  query,
  onQuery,
  count,
  countText,
  onStep,
  focusOnMount,
}: {
  paging: ConvPaging;
  query: string;
  onQuery: (q: string) => void;
  count: number;
  countText: string;
  onStep: (dir: 1 | -1) => void;
  focusOnMount: boolean;
}): ReactElement {
  const searching = query.trim() !== "";
  const inputRef = useRef<HTMLInputElement | null>(null);
  useEffect(() => {
    if (focusOnMount) inputRef.current?.focus();
    // Focus once, when the field opens by the toggle (never when a query forced it open).
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);
  const onKey = (e: KeyboardEvent<HTMLInputElement>): void => {
    if (e.key !== "Enter") return;
    e.preventDefault();
    onStep(e.shiftKey ? -1 : 1);
  };
  return (
    <div className="kb-convrail__search" data-testid="conv-searchbar">
      <div className="kb-convrail__searchrow">
        <input
          ref={inputRef}
          type="search"
          className="kb-convrail__input"
          data-testid="conv-search"
          aria-label="Search loaded turns"
          placeholder="Search loaded turns (excerpts)"
          value={query}
          onChange={(e) => onQuery(e.target.value)}
          onKeyDown={onKey}
        />
        <button
          type="button"
          className="kb-convrail__btn"
          data-testid="conv-search-prev"
          aria-label="Previous match"
          disabled={count === 0}
          onClick={() => onStep(-1)}
        >
          Prev
        </button>
        <button
          type="button"
          className="kb-convrail__btn"
          data-testid="conv-search-next"
          aria-label="Next match"
          disabled={count === 0}
          onClick={() => onStep(1)}
        >
          Next
        </button>
      </div>
      {searching ? (
        <p className="kb-convrail__hint" data-testid="conv-search-count" role="status">
          {countText}
        </p>
      ) : null}
      {searching && !paging.allHeld ? (
        <p className="kb-convrail__hint" data-testid="conv-search-partial">
          Searching {paging.loaded} of {paging.total} loaded turns{" "}
          <button
            type="button"
            className="kb-convrail__btn"
            data-testid="conv-load-all"
            disabled={paging.busy !== null}
            title={paging.total > LOAD_ALL_CAP ? `Stops at ${LOAD_ALL_CAP.toLocaleString("en-US")} turns` : undefined}
            onClick={paging.loadAll}
          >
            Load all
          </button>
        </p>
      ) : null}
    </div>
  );
}
