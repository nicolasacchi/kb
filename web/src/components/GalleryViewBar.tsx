import { useEffect, useState, type CSSProperties } from "react";
import { ViewBar, type Cluster, type Control, type ViewBarTrigger } from "@kb/ui/ViewBar";
import { MoreSheet } from "@kb/ui/MoreSheet";
import { IconBtn } from "@kb/ui/IconBtn";
import { useUrl } from "../hooks/useUrl";
import { useIsMobile } from "../hooks/useIsMobile";
import { useQueryStats } from "./chrome/queryStats";
import SortControl from "./SortControl";
import GroupControl from "./GroupControl";
import ZoomIndicator from "./ZoomIndicator";
import FilterChips, { type FilterToken } from "./FilterChips";
import FolderBreadcrumb from "./FolderBreadcrumb";
import { Icon } from "@kb/ui/icons";
import { cycleDensity, loadPrefs } from "../api/prefs";
import { buildGalleryClusters, hasArrange, parseGalleryView, SORT_CAPTION, viewToParam } from "../lib/galleryControls";
import { defaultDir, parseSortParams, type GroupKey, type SortDir, type SortKey } from "../lib/sort";

const csv = (v: string | null) => (v || "").split(",").filter(Boolean);

/// The folder verbs the phone moves out of the page header and into the View sheet.
export type PhoneFolderVerbs = {
  exact: boolean;
  onExact: () => void;
  onRename: () => void;
  onDownload: () => void;
  onEbook: () => void;
};

/// Phone only: the Library's clusters regrouped for the two sheets. "Arrange" splits into "Sort" (the sort key
/// and its direction) and "Group", and a "Folder" cluster carries the folder verbs while a `?folder=` is active.
/// Every control keeps its `data-kb-viewbar-control` id; the folder verbs keep the `data-kb-act` values the page
/// header gave them. Desktop never calls this, so its clusters (and legends) stay as they were.
export function phoneGalleryClusters(
  base: Cluster[],
  a: { sort: SortKey; dir: SortDir; onSort: (s: SortKey, d: SortDir) => void; folder?: PhoneFolderVerbs },
): Cluster[] {
  const out: Cluster[] = [];
  for (const cl of base) {
    if (cl.label !== "Arrange") {
      out.push(cl);
      continue;
    }
    const sort = cl.controls.filter((c) => c.id === "sort");
    const group = cl.controls.filter((c) => c.id === "group");
    out.push({
      label: "Sort",
      controls: [
        ...sort,
        {
          id: "sort-dir",
          label: a.dir === "desc" ? "descending" : "ascending",
          kind: "button",
          icon: a.dir === "desc" ? <Icon.ArrowDown /> : <Icon.ArrowUp />,
          onSelect: () => a.onSort(a.sort, a.dir === "desc" ? "asc" : "desc"),
        },
      ],
    });
    out.push({ label: "Group", controls: group.map((c) => ({ ...c, icon: <Icon.Folder /> })) });
  }
  if (a.folder) out.push({ label: "Folder", controls: folderVerbControls(a.folder) });
  return out;
}

/// The folder verbs as ViewBar controls, with the `data-kb-act` hooks the page header used to carry. The phone
/// puts them in its View sheet; the desktop bar draws the toggle as an icon and folds the others into More.
export function folderVerbControls(f: PhoneFolderVerbs): Control[] {
  return [
    {
      id: "folder-exact",
      label: "this folder only",
      kind: "toggle",
      active: f.exact,
      attrs: { "data-kb-act": "folder-exact" },
      icon: <Icon.Folder />,
      onSelect: f.onExact,
    },
    {
      id: "folder-rename",
      label: "rename folder",
      kind: "button",
      attrs: { "data-kb-act": "rename-folder" },
      onSelect: f.onRename,
    },
    {
      id: "folder-zip",
      label: "download folder as zip",
      kind: "button",
      attrs: { "data-kb-act": "folder-zip" },
      icon: <Icon.Download />,
      onSelect: f.onDownload,
    },
    {
      id: "folder-ebook",
      label: "make an ebook of this folder",
      kind: "button",
      attrs: { "data-kb-act": "folder-ebook" },
      icon: <Icon.OpenInReader />,
      onSelect: f.onEbook,
    },
  ];
}

/// Desktop only (DK-LIB-A): the quiet Library bar's clusters. Density becomes one icon button that cycles, and a
/// folder filter adds a "Folder" cluster: "this folder only" is an icon toggle in the bar; rename, download-zip and
/// ebook are the cluster's last three controls, which `desktopBarVisible` leaves out of the bar so More holds them.
export function desktopGalleryClusters(base: Cluster[], a: { folder?: PhoneFolderVerbs }): Cluster[] {
  const out = base.map((cl) =>
    cl.label !== "Density"
      ? cl
      : {
          ...cl,
          controls: cl.controls.map(
            (c): Control => ({
              id: c.id,
              kind: c.kind,
              onSelect: c.onSelect,
              label: `Density: ${c.label}`,
              icon: <Icon.Density />,
              iconOnly: true,
            }),
          ),
        },
  );
  if (a.folder) {
    const [exact, ...rest] = folderVerbControls(a.folder);
    out.push({ label: "Folder", controls: [{ ...exact, iconOnly: true, attrs: { ...exact.attrs } }, ...rest] });
  }
  return out;
}

/// How many controls the desktop bar draws before More: all of them, less the folder cluster's rename, zip and ebook.
export function desktopBarVisible(clusters: Cluster[]): number {
  const total = clusters.reduce((n, cl) => n + cl.controls.length, 0);
  return clusters.some((cl) => cl.label === "Folder") ? total - 3 : total;
}

/// The two phone triggers (PHUI2 LIB): Sort (icon plus the current sort as a caption) and View.
export function phoneGalleryTriggers(clusters: Cluster[]): ViewBarTrigger[] {
  const has = (label: string) => clusters.some((c) => c.label === label);
  const out: ViewBarTrigger[] = [];
  if (has("Sort")) out.push({ id: "sort", icon: <Icon.Sort />, label: "Sort", clusters: ["Sort"] });
  out.push({
    id: "view",
    icon: <Icon.Density />,
    label: "View",
    clusters: ["View", "Group", "Density", "Folder", "Panel"].filter(has),
  });
  return out;
}

// The Library's one quiet row under the Spine: where you are (scope, match
// count), the labelled View choice, and this view's controls. Active filters
// ride a second line only while there are any (or the query warned).
export default function GalleryViewBar({
  scope,
  chromeless,
  notesOpen = false,
  onToggleNotes,
  shown,
  folder,
  folderPath,
}: {
  scope: string | null;
  chromeless: boolean;
  /** Notes panel state; the toggle is the bar's right-end control. */
  notesOpen?: boolean;
  onToggleNotes?: () => void;
  /** Rows the Library actually lists; the count reads "N of M" when it differs from the query's total. */
  shown?: number;
  /** The folder verbs: the phone's View sheet, and on desktop the bar (exact toggle) and its More (rename, zip, ebook). */
  folder?: PhoneFolderVerbs;
  /** The active `?folder=` path. Desktop draws it as a breadcrumb in the bar's lead; the phone keeps its page header. */
  folderPath?: string | null;
}) {
  const { params, set, setMany } = useUrl();
  const isMobile = useIsMobile();
  const stats = useQueryStats();
  const [density, setDensity] = useState(() => loadPrefs().density);
  // Another tab changed it: the page follows (`followOtherTabs`), so its button has to.
  useEffect(() => {
    const sync = () => setDensity(loadPrefs().density);
    window.addEventListener("storage", sync);
    return () => window.removeEventListener("storage", sync);
  }, []);

  const view = parseGalleryView(params.get("view"));
  const { sort, dir } = parseSortParams(params);
  const group: GroupKey = params.get("group") === "folder" ? "folder" : "none";

  const tags = csv(params.get("tags"));
  const caps = csv(params.get("caps"));
  const since = params.get("since") || "";
  const indexOnly = params.get("index") === "1";

  const tokens: FilterToken[] = [
    ...tags.map((t) => ({
      k: "tag",
      value: t,
      onRemove: () => set("tags", tags.filter((x) => x !== t).join(",") || null),
      onChange: (n: string) => set("tags", tags.map((x) => (x === t ? n : x)).join(",")),
    })),
    // No folder chip: the folder header's breadcrumb already names (and
    // navigates) the folder, so a chip would say it twice.
    ...caps.map((c) => ({
      k: "cap",
      value: c,
      onRemove: () => set("caps", caps.filter((x) => x !== c).join(",") || null),
      onChange: (n: string) => set("caps", caps.map((x) => (x === c ? n : x)).join(",")),
    })),
    ...(since ? [{ k: "since", value: since, onRemove: () => set("since", null), onChange: (n: string) => set("since", n) }] : []),
    ...(indexOnly ? [{ k: "index", value: "true", onRemove: () => set("index", null) }] : []),
  ];

  // Changing the key resets the direction to that key's default, so the
  // dropdown matches a deep link to the same sort.
  const onSort = (s: SortKey, d: SortDir) =>
    setMany({ sort: s === "recent" ? null : s, dir: d === defaultDir(s) ? null : d });
  const onGroup = (g: GroupKey) => set("group", g === "none" ? null : g);

  const baseClusters = buildGalleryClusters({
    view,
    sort,
    dir,
    group,
    density,
    // `grid` is the default and stays out of the URL, as before.
    onView: (v) => set("view", viewToParam(v)),
    onSort,
    onGroup,
    onDensity: () => setDensity(cycleDensity()),
    notes: onToggleNotes && !chromeless ? { open: notesOpen, onToggle: onToggleNotes } : undefined,
  });

  const clusters = isMobile
    ? phoneGalleryClusters(baseClusters, { sort, dir, onSort, folder: chromeless ? undefined : folder })
    : desktopGalleryClusters(baseClusters, { folder: chromeless ? undefined : folder });
  const triggers = isMobile ? phoneGalleryTriggers(clusters) : undefined;
  const [warnOpen, setWarnOpen] = useState(false);

  const showStats = !chromeless && stats !== undefined;
  const count = showStats
    ? `${
        shown !== undefined && shown !== stats.total
          ? `showing ${shown.toLocaleString()} of ${stats.total.toLocaleString()}`
          : `${stats.total.toLocaleString()} match${stats.total === 1 ? "" : "es"}`
      }`
    : undefined;
  const warnings = showStats ? stats.warnings : [];

  return (
    <div
      className="kb-gallery-viewbar"
      role="search"
      style={
        isMobile && hasArrange(view)
          ? ({ "--kb-sort-caption": JSON.stringify(SORT_CAPTION[sort]) } as CSSProperties)
          : undefined
      }
    >
      <ViewBar
        title={scope || "all corpora"}
        ariaLabel="Library view"
        count={count}
        clusters={clusters}
        // Phones show the View choice and fold the rest behind More. The desktop bar is quiet: no cluster legends
        // are painted (they stay in the DOM for assistive tech), the breadcrumb rides the lead, and More holds
        // the folder's rename, zip and ebook.
        maxVisible={isMobile ? 1 : desktopBarVisible(clusters)}
        {...(isMobile
          ? { overflow: "sheet" as const, triggers }
          : {
              hideLegends: true,
              moreIcon: <Icon.More />,
              lead:
                folderPath ? (
                  <FolderBreadcrumb path={folderPath} onNavigate={(f) => set("folder", f)} bar />
                ) : undefined,
            })}
        renderControl={(c, node) => {
          if (c.id === "sort") return <SortControl sort={sort} dir={dir} onSort={onSort} hideDir={isMobile} />;
          if (c.id === "notes")
            return (
              <IconBtn
                label="Notes"
                titleText="notes for the current folder / kb"
                icon={<Icon.Note />}
                className={`gallery-notes-toggle ${notesOpen ? "is-on" : ""}`}
                onClick={onToggleNotes}
                aria-pressed={notesOpen}
              />
            );
          if (c.id === "group") return <GroupControl group={group} onGroup={onGroup} />;
          if (c.id === "view")
            return (
              <>
                {node}
                {!isMobile && <ZoomIndicator view={view} />}
              </>
            );
          return node;
        }}
      />
      {(tokens.length > 0 || warnings.length > 0) && !chromeless && (
        <div className="kb-gallery-viewbar__filters">
          <FilterChips tokens={tokens} />
          {warnings.length > 0 &&
            (isMobile ? (
              <>
                <IconBtn
                  label="query warnings"
                  icon={<Icon.Warn />}
                  tone="warn"
                  badge={warnings.length}
                  className="kb-gallery-viewbar__warn"
                  aria-haspopup="dialog"
                  aria-expanded={warnOpen}
                  onClick={() => setWarnOpen(true)}
                />
                <MoreSheet
                  open={warnOpen}
                  onClose={() => setWarnOpen(false)}
                  title="query warnings"
                  rows={warnings.map((w) => ({ kind: "action" as const, label: w, icon: <Icon.Warn /> }))}
                />
              </>
            ) : (
              <span className="kb-gallery-viewbar__warn" title={warnings.join("\n")} role="status">
                query warnings
              </span>
            ))}
        </div>
      )}
    </div>
  );
}
