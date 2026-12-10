import { Icon } from "@kb/ui/icons";
import { defaultDir, type SortKey, type SortDir } from "../lib/sort";

// SortControl — the Library bar's sort key dropdown plus an always-visible
// direction toggle (an arrow icon; every key sorts both ways). URL state lives
// on the route; this is a controlled component.

type Props = {
  sort: SortKey;
  dir: SortDir;
  onSort: (sort: SortKey, dir: SortDir) => void;
  /// Phone: the Sort sheet carries its own icon direction toggle (`sort-dir`), so the glyph button is not drawn twice.
  hideDir?: boolean;
};

const OPTIONS: { key: SortKey; label: string }[] = [
  { key: "recent", label: "recent (modified)" },
  { key: "indexed", label: "recent (indexed)" },
  { key: "created", label: "recent (created)" },
  { key: "title", label: "title A→Z" },
  { key: "words", label: "words" },
];

export default function SortControl({ sort, dir, onSort, hideDir }: Props) {
  return (
    <div className="sort-control" role="group" aria-label="sort">
      <select
        className="sort-control__select"
        aria-label="sort"
        value={sort}
        onChange={(e) => {
          // Changing the key resets direction to that key's default
          // (title→asc, others→desc) so the dropdown matches a deep
          // link to the same sort. The arrow button below owns explicit
          // direction flips.
          const key = e.target.value as SortKey;
          onSort(key, defaultDir(key));
        }}
      >
        {OPTIONS.map((o) => (
          <option key={o.key} value={o.key}>
            {o.label}
          </option>
        ))}
      </select>
      {!hideDir && (
        <button
          type="button"
          className="sort-control__dir"
          aria-label={dir === "desc" ? "descending" : "ascending"}
          title={dir === "desc" ? "descending: click for ascending" : "ascending: click for descending"}
          onClick={() => onSort(sort, dir === "desc" ? "asc" : "desc")}
        >
          {dir === "desc" ? <Icon.ArrowDown /> : <Icon.ArrowUp />}
        </button>
      )}
    </div>
  );
}
