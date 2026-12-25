import { useState } from "react";
import type { TagSummary } from "../../../api/client";

// FS3 — tristate tag chips for the search rail. Each chip cycles
// none → include → exclude → none. Include is any-of (`tags`); exclude is
// none-of (`exclude_tags`); the parent recomputes both sets and writes
// them in one setMany. Single-kb only — a tag list is per-corpus, so the
// rail hides this section under scope=all. Colour matches the gallery
// sidebar (`hsl(seed % 360, 64%, 64%)`).
//
// The list is cut like the Library's: the first few tags and an "N more"
// button. (It used to scroll inside a box that did not say so, which hid every
// tag past the fifteenth.) A tag in use is never hidden.

/// Tags drawn before the "N more" button.
export const TAG_FILTER_CAP = 15;

type Props = {
  tags: TagSummary[];
  include: ReadonlySet<string>;
  exclude: ReadonlySet<string>;
  onCycle: (name: string) => void;
};

export default function TagFilter({ tags, include, exclude, onCycle }: Props) {
  const [all, setAll] = useState(false);
  if (tags.length === 0) {
    return <div className="kb-search-rail__empty">no tags in this corpus</div>;
  }
  const shown = all
    ? tags
    : tags.filter((t, i) => i < TAG_FILTER_CAP || include.has(t.name) || exclude.has(t.name));
  const hidden = tags.length - shown.length;
  return (
    <div className="kb-search-rail__tags">
      {shown.map((t) => {
        const state = include.has(t.name)
          ? "include"
          : exclude.has(t.name)
            ? "exclude"
            : "none";
        const hint =
          state === "include"
            ? "Only artifacts with this tag. Click to leave them out instead."
            : state === "exclude"
              ? "Artifacts with this tag are left out. Click to clear."
              : `${t.count} artifact${t.count === 1 ? "" : "s"}. Click to show only these.`;
        return (
          <button
            key={t.name}
            type="button"
            className="kb-search-rail__tag"
            data-state={state}
            aria-pressed={state !== "none"}
            title={hint}
            onClick={() => onCycle(t.name)}
          >
            <span
              className="kb-search-rail__tagdot"
              style={{ background: `hsl(${t.color_seed % 360}, 64%, 64%)` }}
            />
            {state === "exclude" && <span className="kb-search-rail__tagnot">not</span>}
            <span className="kb-search-rail__tagname">{t.name}</span>
            <span className="kb-search-rail__tagct">{t.count}</span>
          </button>
        );
      })}
      {hidden > 0 && (
        <button type="button" className="kb-search-rail__more" onClick={() => setAll(true)}>
          {hidden} more
        </button>
      )}
    </div>
  );
}
