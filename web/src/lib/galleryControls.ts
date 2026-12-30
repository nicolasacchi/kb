import type { SortDir, SortKey } from "./sort";
import { defaultDir } from "./sort";

// The Library's `?view=` values, in the order the View panel lists them, with the label each carries. `docs` is the
// default and stays out of the address; the others are written as they always were.
export const GALLERY_VIEWS = [
  { value: "docs", label: "List" },
  { value: "grid", label: "Cards" },
  { value: "atlas", label: "Map" },
  { value: "history", label: "Timeline" },
  { value: "press", label: "Front page" },
  { value: "list", label: "Table" },
  { value: "canvas", label: "Canvas" },
] as const;

export type GalleryView = (typeof GALLERY_VIEWS)[number]["value"];

/** How many of them are on the panel at once; the rest are behind "More views". */
export const MAIN_VIEWS = 3;

/// `?view=` parsed once; anything unknown is the default List.
export function parseGalleryView(raw: string | null): GalleryView {
  return GALLERY_VIEWS.some((v) => v.value === raw) ? (raw as GalleryView) : "docs";
}

/// The `?view=` param for a view: the List is the default and stays out of the URL.
export function viewToParam(v: GalleryView): string | null {
  return v === "docs" ? null : v;
}

/// The order means something on the views that list rows.
export function hasOrder(view: GalleryView): boolean {
  return view === "docs" || view === "grid" || view === "list";
}

export const SORT_OPTIONS: { value: SortKey; label: string }[] = [
  { value: "recent", label: "Newest first" },
  { value: "title", label: "Title" },
  { value: "words", label: "Longest first" },
];

/// The orders an address (or a column heading of the Table) can also ask for. Offered only while one is in force,
/// so the panel never shows an order without its name.
const OTHER_SORTS: Partial<Record<SortKey, string>> = {
  indexed: "Last indexed",
  created: "Last created",
};

export function sortOptions(current: SortKey): { value: SortKey; label: string }[] {
  const other = OTHER_SORTS[current];
  return other ? [...SORT_OPTIONS, { value: current, label: other }] : SORT_OPTIONS;
}

/// What a sort writes to the address: the defaults stay out of it.
export function sortToParams(s: SortKey, d: SortDir = defaultDir(s)): Record<string, string | null> {
  return { sort: s === "recent" ? null : s, dir: d === defaultDir(s) ? null : d };
}
