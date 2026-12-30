// CONVPAGE/CONV2 — the controls of the Conversation rail header. Text only; no
// fetching here (the hook owns it). The header is two rows: ConvFilterRow
// (filters, Mine only, search toggle) and ConvMetaRow (one quiet meta line plus
// compact buttons); what loads older turns (ConvOlder) stands in the list, at the
// end where they come; the search field, the live-capture hint and the status
// lines render only when relevant.

import { useEffect, useRef, type KeyboardEvent, type ReactElement } from "react";
import { Icon } from "@kb/ui/icons";
import { LongPressLabelView, useLongPressLabel } from "@kb/ui/useLongPressLabel";
import { usePhonePanel } from "../../hooks/useIsMobile";
import { RESET_MESSAGE } from "./convPages";
import { LIVE_CAPTURE_HINT, loadedCaption, type ConvFilter } from "./conversationRows";
import type { ConvOrder } from "./convOrder";
import type { ConvPaging } from "./useConvPaging";

const FILTER_LABEL: Record<ConvFilter, string> = {
  all: "All",
  questions: "Questions",
  answers: "Answers",
  bookmarks: "Bookmarks",
};

/** PHUICONV: the phone's filters are icon-only radios (the name is the aria-label and the long-press label). */
const FILTER_ICON: Record<ConvFilter, "List" | "Comment" | "Spark" | "Star"> = {
  all: "List",
  questions: "Comment",
  answers: "Spark",
  bookmarks: "Star",
};

/** Row 1: the radio filters (Bookmarks only when offered), Mine only, the search toggle. */
export function ConvFilterRow({
  filters,
  filter,
  onFilter,
  bookmarkCount,
  noted,
  mine,
  onMine,
  searchOpen,
  onSearchToggle,
}: {
  filters: readonly ConvFilter[];
  filter: ConvFilter;
  onFilter: (f: ConvFilter) => void;
  /** Starred or noted turns. */
  bookmarkCount: number;
  /** At least one turn carries a note (the pill then says "or noted"). */
  noted: boolean;
  mine: boolean;
  onMine: (v: boolean) => void;
  searchOpen: boolean;
  onSearchToggle: () => void;
}): ReactElement {
  const phone = usePhonePanel();
  const lp = useLongPressLabel();
  return (
    <div className="kb-convrail__row1">
      <div className={`kb-convrail__filters${phone ? "" : " kb-convrail__filters--cells"}`} role="radiogroup" aria-label="Filter turns">
        {phone
          ? filters.map((f) => {
              const FilterIcon = Icon[FILTER_ICON[f]];
              const label = f === "bookmarks" ? `Bookmarks (${bookmarkCount})` : FILTER_LABEL[f];
              return (
                <button
                  key={f}
                  type="button"
                  role="radio"
                  aria-checked={filter === f}
                  className="kb-convrail__filter kb-convrail__iconbtn kb-convrail__tab"
                  data-testid={`conv-filter-${f}`}
                  aria-label={label}
                  title={f === "bookmarks" ? `${noted ? "Bookmarked or noted turns" : "Bookmarked turns"} (${bookmarkCount})` : label}
                  onClick={() => onFilter(f)}
                  {...lp.bind}
                >
                  <FilterIcon width={18} height={18} aria-hidden="true" focusable={false} />
                  {f === "bookmarks" && bookmarkCount > 0 ? (
                    <span className="kb-convrail__bmcount" data-count={bookmarkCount} aria-hidden="true" />
                  ) : null}
                </button>
              );
            })
          : filters.map((f) => {
              // DK-TERM-B: the desktop tab is the phone's icon tab in an equal cell. Its name stays in the
              // DOM in every cell (visibility hidden when unselected) and shows under the icon of the selected
              // tab, so selecting never changes a cell's width or the row height.
              const FilterIcon = Icon[FILTER_ICON[f]];
              const label = f === "bookmarks" ? `Bookmarks (${bookmarkCount})` : FILTER_LABEL[f];
              return (
                <button
                  key={f}
                  type="button"
                  role="radio"
                  aria-checked={filter === f}
                  className="kb-convrail__filter kb-convrail__iconbtn kb-convrail__tab kb-convrail__tab--cell"
                  data-testid={`conv-filter-${f}`}
                  aria-label={label}
                  title={f === "bookmarks" ? `${noted ? "Bookmarked or noted turns" : "Bookmarked turns"} (${bookmarkCount})` : label}
                  onClick={() => onFilter(f)}
                >
                  <FilterIcon width={16} height={16} aria-hidden="true" focusable={false} />
                  <span className="kb-convrail__tabname">{FILTER_LABEL[f]}</span>
                  {f === "bookmarks" && bookmarkCount > 0 ? (
                    <span className="kb-convrail__bmcount" data-count={bookmarkCount} aria-hidden="true" />
                  ) : null}
                </button>
              );
            })}
      </div>
      <button
        type="button"
        className={phone ? "kb-convrail__filter" : "kb-convrail__filter kb-convrail__iconbtn kb-convrail__mine"}
        data-testid="conv-filter-mine"
        aria-pressed={mine}
        aria-label="Mine only"
        title="Mine only: show prompts, hide answer excerpts"
        onClick={() => onMine(!mine)}
      >
        {phone ? "Mine" : <Icon.User width={16} height={16} aria-hidden="true" focusable={false} />}
      </button>
      <button
        type="button"
        className="kb-convrail__filter kb-convrail__iconbtn"
        data-testid="conv-search-toggle"
        aria-expanded={searchOpen}
        aria-label="Search turns"
        title="Search turns"
        onClick={onSearchToggle}
        {...(phone ? lp.bind : {})}
      >
        <Icon.Search />
      </button>
      {phone ? <LongPressLabelView label={lp.label} /> : null}
    </div>
  );
}

/** Turns the list over. It is named after the order that shows: an icon in the desktop's row, words on the phone. */
function ConvOrderButton({ order, onOrder, words = false }: { order: ConvOrder; onOrder: (o: ConvOrder) => void; words?: boolean }): ReactElement {
  const newest = order === "newest";
  const name = newest ? "Newest first" : "Oldest first";
  return (
    <button
      type="button"
      className="kb-convrail__btn kb-convrail__iconbtn"
      data-testid="conv-order"
      data-order={order}
      aria-label={name}
      title={newest ? "Newest first. Click for oldest first" : "Oldest first. Click for newest first"}
      onClick={() => onOrder(newest ? "oldest" : "newest")}
    >
      <Icon.Sort width={14} height={14} aria-hidden="true" focusable={false} />
      {words ? name : null}
    </button>
  );
}

/** What the info button opens. The phone's row has no room for the order control: there it is in here. */
export function ConvDetails({ order, onOrder }: { order: ConvOrder; onOrder: (o: ConvOrder) => void }): ReactElement {
  const phone = usePhonePanel();
  return (
    <>
      {phone ? (
        <div className="kb-convrail__pagerbtns">
          <ConvOrderButton order={order} onOrder={onOrder} words />
        </div>
      ) : null}
      <p className="kb-convrail__hint">{LIVE_CAPTURE_HINT}</p>
    </>
  );
}

/** Row 2: "N of M turns loaded · As of last capture, ..." and the compact buttons: the order (not on the phone), Latest and Oldest. */
export function ConvMetaRow({
  paging,
  fresh,
  onFirst,
  onLatest,
  order,
  onOrder,
  bookmarkNav,
  hintOpen,
  onHintToggle,
}: {
  paging: ConvPaging;
  fresh: string;
  onFirst: () => void;
  onLatest: () => void;
  order: ConvOrder;
  onOrder: (o: ConvOrder) => void;
  /** Present only when at least one bookmarked row is in the list. */
  bookmarkNav: { onStep: (dir: 1 | -1) => void } | null;
  hintOpen: boolean;
  onHintToggle: () => void;
}): ReactElement {
  const busy = paging.busy !== null;
  const loaded = loadedCaption(paging.loaded, paging.total);
  const phone = usePhonePanel();
  const lp = useLongPressLabel();
  const newest = order === "newest";
  // On the phone these are arrows: up is the end at the top, and that button comes first.
  const up = <Icon.ArrowUp width={18} height={18} aria-hidden="true" focusable={false} />;
  const down = <Icon.ArrowDown width={18} height={18} aria-hidden="true" focusable={false} />;
  const oldestBtn = (
    <button
      key="oldest"
      type="button"
      className={phone ? "kb-convrail__btn kb-convrail__iconbtn" : "kb-convrail__btn"}
      data-testid="conv-jump-first"
      aria-label={phone ? "Oldest turn" : "Jump to oldest"}
      title="Jump to oldest turn"
      disabled={busy}
      onClick={onFirst}
      {...(phone ? lp.bind : {})}
    >
      {phone ? (newest ? down : up) : "Oldest"}
    </button>
  );
  const latestBtn = (
    <button
      key="latest"
      type="button"
      className={phone ? "kb-convrail__btn kb-convrail__iconbtn" : "kb-convrail__btn"}
      data-testid="conv-jump-latest"
      aria-label={phone ? "Latest turn" : "Jump to latest"}
      title="Jump to latest turn"
      onClick={onLatest}
      {...(phone ? lp.bind : {})}
    >
      {phone ? (newest ? up : down) : "Latest"}
    </button>
  );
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
        {phone ? null : <ConvOrderButton order={order} onOrder={onOrder} />}
        {newest ? [latestBtn, oldestBtn] : [oldestBtn, latestBtn]}
        <button
          type="button"
          className="kb-convrail__btn kb-convrail__iconbtn"
          data-testid="conv-hint-toggle"
          aria-expanded={hintOpen}
          aria-label={phone ? "Details" : "About live capture"}
          title="About live capture"
          onClick={onHintToggle}
          {...(phone ? lp.bind : {})}
        >
          {phone ? <Icon.Info width={18} height={18} aria-hidden="true" focusable={false} /> : "i"}
        </button>
        {phone ? <LongPressLabelView label={lp.label} /> : null}
      </div>
    </div>
  );
}

const progressText = (p: ConvPaging["progress"]): string =>
  p ? `Loading turns: ${p.loaded} of ${p.total} loaded` : "Loading turns";

/** Loads the turns before the oldest one held, and says there how that goes. While it loads the button says so and
 *  keeps its place and the focus. */
export function ConvOlder({
  busy,
  progress,
  message,
  onLoad,
  onCancel,
}: {
  busy: ConvPaging["busy"];
  progress: ConvPaging["progress"];
  /** What this control's last press came to, when it did not load. */
  message: string | null;
  onLoad: () => void;
  onCancel: () => void;
}): ReactElement {
  const loading = busy === "earlier";
  return (
    <div className="kb-convrail__older" data-testid="conv-older">
      <button
        type="button"
        className="kb-convrail__btn"
        data-testid="conv-load-earlier"
        aria-disabled={busy !== null}
        aria-busy={loading}
        onClick={busy === null ? onLoad : undefined}
      >
        {loading ? <span data-testid="conv-progress">{progressText(progress)}</span> : "Load earlier turns"}
      </button>
      {loading ? (
        <button type="button" className="kb-convrail__btn" data-testid="conv-cancel" onClick={onCancel}>
          Cancel
        </button>
      ) : null}
      {message ? (
        <p className="kb-convrail__hint kb-convrail__hint--warn" data-testid="conv-page-note" role="status">
          {message}
        </p>
      ) : null}
    </div>
  );
}

/** Progress, reset and page-note lines of what the header asked for: rendered only while present. */
export function ConvPagerNotes({ paging }: { paging: ConvPaging }): ReactElement | null {
  const busy = paging.busy !== null && paging.busy !== "earlier";
  const message = paging.messageOf === "earlier" ? null : paging.message;
  if (!busy && !paging.reset && !message) return null;
  return (
    <>
      {busy ? (
        <p className="kb-convrail__hint" data-testid="conv-progress" role="status">
          {progressText(paging.progress)}{" "}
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
      {message ? (
        <p className="kb-convrail__hint kb-convrail__hint--warn" data-testid="conv-page-note" role="status">
          {message}
        </p>
      ) : null}
    </>
  );
}

/** The expanded search field: mounted only while the toggle is on or a query is active. */
export function ConvSearchBar({
  query,
  onQuery,
  count,
  countText,
  onStep,
  focusOnMount,
}: {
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
          aria-label="Search turns"
          placeholder="Search turns"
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
    </div>
  );
}
