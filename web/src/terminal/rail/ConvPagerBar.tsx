// CONVPAGE — the paging and search controls of the Conversation rail. Text
// only; no fetching here (the hook owns it).

import type { KeyboardEvent, ReactElement } from "react";
import { LOAD_ALL_CAP, RESET_MESSAGE } from "./convPages";
import { loadedCaption } from "./conversationRows";
import type { ConvPaging } from "./useConvPaging";

export function ConvPagerBar({
  paging,
  onFirst,
  onLatest,
}: {
  paging: ConvPaging;
  onFirst: () => void;
  onLatest: () => void;
}): ReactElement {
  const busy = paging.busy !== null;
  return (
    <div className="kb-convrail__pager" data-testid="conv-pager">
      <p className="kb-convrail__hint" data-testid="conv-loaded">
        {loadedCaption(paging.loaded, paging.total)}
      </p>
      <div className="kb-convrail__pagerbtns">
        {paging.allHeld ? null : (
          <button
            type="button"
            className="kb-convrail__btn"
            data-testid="conv-load-earlier"
            disabled={busy}
            onClick={paging.loadEarlier}
          >
            Load earlier
          </button>
        )}
        <button type="button" className="kb-convrail__btn" data-testid="conv-jump-first" disabled={busy} onClick={onFirst}>
          Jump to first
        </button>
        <button type="button" className="kb-convrail__btn" data-testid="conv-jump-latest" onClick={onLatest}>
          Jump to latest
        </button>
      </div>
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
    </div>
  );
}

export function ConvSearchBar({
  paging,
  query,
  onQuery,
  mine,
  onMine,
  count,
  countText,
  onStep,
}: {
  paging: ConvPaging;
  query: string;
  onQuery: (q: string) => void;
  mine: boolean;
  onMine: (v: boolean) => void;
  count: number;
  countText: string;
  onStep: (dir: 1 | -1) => void;
}): ReactElement {
  const searching = query.trim() !== "";
  const onKey = (e: KeyboardEvent<HTMLInputElement>): void => {
    if (e.key !== "Enter") return;
    e.preventDefault();
    onStep(e.shiftKey ? -1 : 1);
  };
  return (
    <div className="kb-convrail__search" data-testid="conv-searchbar">
      <div className="kb-convrail__searchrow">
        <input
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
        <button
          type="button"
          className="kb-convrail__filter"
          data-testid="conv-filter-mine"
          aria-pressed={mine}
          onClick={() => onMine(!mine)}
        >
          Mine only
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
