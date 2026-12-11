import { useId, useState } from "react";
import { Icon } from "@kb/ui/icons";
import { InlineNameField } from "@kb/ui/InlineNameField";
import { Sheet, type Detent } from "@kb/ui/Sheet";
import { useIsMobile } from "../../hooks/useIsMobile";
import { useSavedQueries } from "../../hooks/useSavedQueries";
import { useRecentQueries } from "../../hooks/useRecentQueries";
import { useUrl } from "../../hooks/useUrl";
import type { SearchMode } from "../../api/client";

// FS8 — saved searches + recent queries, in a dropdown under the search
// box. Because the whole faceted search state lives in the URL, a saved
// search is just its querystring: useSavedQueries snapshots
// `location.search` + pathname (localStorage + the daemon's canonical
// store) and restoring is one navigate. Recents come from the per-kb
// queries ring. No new persistence layer.

type Props = {
  kb?: string;
  onApplyQuery: (q: string, mode?: SearchMode) => void;
  /** Phone only: the page owns the open state so the Saved sheet and the filters sheet are mutually exclusive. */
  sheetOpen?: boolean;
  onSheetOpenChange?: (open: boolean) => void;
};

export default function SearchSavedBar({ kb, onApplyQuery, sheetOpen, onSheetOpenChange }: Props) {
  const phone = useIsMobile();
  const [ownOpen, setOwnOpen] = useState(false);
  const controlled = phone && sheetOpen !== undefined && onSheetOpenChange !== undefined;
  const open = (controlled ? sheetOpen : ownOpen) ?? false;
  const setOpen = (v: boolean | ((o: boolean) => boolean)) => {
    const next = typeof v === "function" ? v(open) : v;
    if (!next) setNaming(false);
    if (controlled) onSheetOpenChange?.(next);
    else setOwnOpen(next);
  };
  const [detent, setDetent] = useState<Detent>("peek");
  // DKLIBB: on a desktop Saved and Recent are two icon buttons over one popover; `tab` is the one it shows.
  const [tab, setTab] = useState<"saved" | "recent">("saved");
  const [naming, setNaming] = useState(false);
  const panelId = useId();
  const { queries: saved, save, remove } = useSavedQueries();
  // A desktop reads the ring up front (the Recent badge counts it); a phone only when its sheet is open.
  const recents = useRecentQueries(kb, open || !phone);
  const { navigate } = useUrl();

  // DKLIBB: the name is asked INLINE (no browser prompt): Enter saves, Esc cancels.
  const nameField = naming ? (
    <div className="kb-search-saved__name">
      <InlineNameField
        label="Save this search as"
        placeholder="Name this search"
        onConfirm={(name) => {
          save(name);
          setNaming(false);
        }}
        onCancel={() => setNaming(false)}
      />
    </div>
  ) : null;

  const savedSection = (
    <>
      <div className="kb-search-saved__sect">
        <span>Saved</span>
        <button type="button" className="kb-search-saved__save" onClick={() => setNaming(true)}>
          + save current
        </button>
      </div>
      {nameField}
      {saved.length === 0 ? (
        <div className="kb-search-saved__empty">none saved yet</div>
      ) : (
        saved.map((s) => (
          <div key={s.name} className="kb-search-saved__row">
            <button
              type="button"
              className="kb-search-saved__apply"
              onClick={() => {
                setOpen(false);
                navigate(`${s.path}${s.search}`);
              }}
            >
              {s.name}
            </button>
            <button
              type="button"
              className="kb-search-saved__x"
              aria-label={`delete ${s.name}`}
              onClick={() => remove(s.name)}
            >
              <Icon.X />
            </button>
          </div>
        ))
      )}
    </>
  );

  const recentRows = recents.map((r, i) => (
    <button
      key={`${r.q}-${i}`}
      type="button"
      className="kb-search-saved__apply kb-search-saved__recent"
      onClick={() => {
        setOpen(false);
        onApplyQuery(r.q, r.mode as SearchMode);
      }}
    >
      <span className="kb-search-saved__q">{r.q}</span>
      <span className="kb-search-saved__hits">{r.hits}</span>
    </button>
  ));

  const panel = (
    <>
      {savedSection}
      {recents.length > 0 && (
        <>
          <div className="kb-search-saved__sect">
            <span>Recent</span>
          </div>
          {recentRows}
        </>
      )}
    </>
  );

  const deskPanel =
    tab === "saved" ? (
      savedSection
    ) : (
      <>
        <div className="kb-search-saved__sect">
          <span>Recent</span>
        </div>
        {recents.length === 0 ? <div className="kb-search-saved__empty">no recent searches</div> : recentRows}
      </>
    );

  const toggleDesk = (which: "saved" | "recent") => {
    if (open && tab === which) setOpen(false);
    else {
      setTab(which);
      setOpen(true);
    }
  };

  if (!phone) {
    return (
      <div className="kb-search-saved kb-search-saved--desk">
        <button
          type="button"
          className="kb-search-saved__btn kb-search-saved__icon"
          aria-label="Saved searches"
          title="Saved searches"
          aria-expanded={open && tab === "saved"}
          aria-haspopup="menu"
          aria-controls={open && tab === "saved" ? panelId : undefined}
          onClick={() => toggleDesk("saved")}
        >
          <Icon.Bookmark aria-hidden="true" />
          {saved.length > 0 && (
            <span className="kb-search-saved__badge" aria-hidden="true">
              {saved.length}
            </span>
          )}
          {/* The words stay in the DOM (visually hidden) for text assertions and reading order. */}
          <span className="kb-search__sr" aria-hidden="true">
            Saved · Recent
          </span>
        </button>
        <button
          type="button"
          className="kb-search-saved__recentbtn kb-search-saved__icon"
          aria-label="Recent searches"
          title="Recent searches"
          aria-expanded={open && tab === "recent"}
          aria-haspopup="menu"
          aria-controls={open && tab === "recent" ? panelId : undefined}
          onClick={() => toggleDesk("recent")}
        >
          <Icon.Clock aria-hidden="true" />
          {recents.length > 0 && (
            <span className="kb-search-saved__badge" aria-hidden="true">
              {recents.length}
            </span>
          )}
        </button>
        {open && (
          <>
            <button
              type="button"
              className="kb-search-saved__backdrop"
              aria-hidden="true"
              tabIndex={-1}
              onClick={() => setOpen(false)}
            />
            <div id={panelId} className="kb-search-saved__panel" role="menu">
              {deskPanel}
            </div>
          </>
        )}
      </div>
    );
  }

  return (
    <div className="kb-search-saved">
      <button
        type="button"
        className="kb-search-saved__btn"
        aria-expanded={open}
        onClick={() => setOpen((o) => !o)}
        aria-label="saved and recent searches"
        aria-haspopup="dialog"
        title="Saved"
      >
        <Icon.Bookmark aria-hidden="true" />
      </button>
      <Sheet
        open={open}
        detent={detent}
        onDetentChange={setDetent}
        onClose={() => setOpen(false)}
        title="saved and recent searches"
        titleHidden
        slim
        peek="fit"
        full="80dvh"
        id="kb-search-saved"
      >
        <div className="kb-search-saved__panel kb-search-saved__panel--sheet">{panel}</div>
      </Sheet>
    </div>
  );
}
