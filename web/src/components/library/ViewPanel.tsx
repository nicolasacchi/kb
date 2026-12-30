import { useState } from "react";
import { Disclosure } from "@kb/ui/Disclosure";
import { setDensity, type Density } from "../../api/prefs";
import { useUrl } from "../../hooks/useUrl";
import {
  GALLERY_VIEWS,
  hasOrder,
  MAIN_VIEWS,
  parseGalleryView,
  sortOptions,
  sortToParams,
  viewToParam,
  type GalleryView,
} from "../../lib/galleryControls";
import { defaultDir, parseSortParams } from "../../lib/sort";

// How the Library shows its documents: the view, their order, and how much room a row takes. One content for the
// panel on the computer and the sheet on a phone.

function Pick({ label, on, onPick, attr }: { label: string; on: boolean; onPick: () => void; attr: Record<string, string> }) {
  return (
    <button type="button" className={`kb-lib__pick ${on ? "is-on" : ""}`} aria-pressed={on} onClick={onPick} {...attr}>
      {label}
    </button>
  );
}

export default function ViewPanel({
  density,
  onDensity,
  onDone,
}: {
  density: Density;
  onDensity: (d: Density) => void;
  /** A view was chosen: the panel has done its work. */
  onDone: () => void;
}) {
  const { params, set, setMany } = useUrl();
  const view = parseGalleryView(params.get("view"));
  const { sort, dir } = parseSortParams(params);
  const byFolder = params.get("group") === "folder";
  const pick = (v: { value: GalleryView; label: string }) => (
    <Pick
      key={v.value}
      label={v.label}
      on={v.value === view}
      attr={{ "data-kb-view": v.value }}
      onPick={() => {
        set("view", viewToParam(v.value));
        onDone();
      }}
    />
  );
  const [compact, setCompact] = useState(density === "compact");
  return (
    <>
      <div className="kb-lib__picks" role="group" aria-label="View">
        {GALLERY_VIEWS.slice(0, MAIN_VIEWS).map(pick)}
      </div>
      <Disclosure
        title="More views"
        className="kb-lib__further"
        defaultOpen={GALLERY_VIEWS.findIndex((v) => v.value === view) >= MAIN_VIEWS}
      >
        <div className="kb-lib__picks">{GALLERY_VIEWS.slice(MAIN_VIEWS).map(pick)}</div>
      </Disclosure>
      {hasOrder(view) && (
        <>
          <h3 className="kb-lib__panel-h">Order</h3>
          <div className="kb-lib__picks" role="group" aria-label="Order">
            {sortOptions(sort).map((s) => (
              <Pick
                key={s.value}
                label={s.label}
                on={s.value === sort}
                attr={{ "data-kb-sort": s.value }}
                onPick={() => setMany(sortToParams(s.value))}
              />
            ))}
          </div>
          <label className="kb-lib__switch">
            <input
              type="checkbox"
              checked={dir !== defaultDir(sort)}
              onChange={() => setMany(sortToParams(sort, dir === "asc" ? "desc" : "asc"))}
            />
            <span>Reverse order</span>
          </label>
          {view !== "docs" && (
            <label className="kb-lib__switch">
              <input type="checkbox" checked={byFolder} onChange={() => set("group", byFolder ? null : "folder")} />
              <span>By folder</span>
            </label>
          )}
          <label className="kb-lib__switch">
            <input
              type="checkbox"
              checked={compact}
              onChange={() => {
                const next: Density = compact ? "comfy" : "compact";
                setCompact(!compact);
                setDensity(next);
                onDensity(next);
              }}
            />
            <span>Compact rows</span>
          </label>
        </>
      )}
    </>
  );
}
