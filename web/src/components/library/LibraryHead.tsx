import { useState, type FormEvent, type ReactNode } from "react";
import { Link, useNavigate } from "react-router-dom";
import { Icon } from "@kb/ui/icons";
import { IconBtn } from "@kb/ui/IconBtn";
import { Menu } from "@kb/ui/Menu";
import { PageHeader } from "@kb/ui/PageHeader";
import type { Density } from "../../api/prefs";
import { useNavKb } from "../../hooks/useDocumentKb";
import { withKb } from "../../lib/navItems";
import FilterPanel from "./FilterPanel";
import Panel from "./Panel";
import ViewPanel from "./ViewPanel";

/** A verb of the page (Notes) or of the open folder. `on` marks one that is switched on or off. */
export type LibraryAction = {
  id: string;
  label: string;
  icon: ReactNode;
  on?: boolean;
  onSelect: () => void;
};

const addDocument = () => window.dispatchEvent(new CustomEvent("kb:capture.open"));

/** The words of the field "Search documents": documents only, this corpus first (routes/search.tsx reads `kb`, `q` and
 *  `kind`). Conversations and memories are one choice away on that page. */
export function searchHref(kb: string | null, q: string): string {
  const p = new URLSearchParams();
  if (kb) p.set("kb", kb);
  p.set("q", q);
  p.set("kind", "documents");
  return `/search?${p.toString()}`;
}

function DocumentSearch({ kb }: { kb: string | null }) {
  const navigate = useNavigate();
  const [q, setQ] = useState("");
  const submit = (e: FormEvent) => {
    e.preventDefault();
    if (q.trim()) navigate(searchHref(kb, q.trim()));
  };
  return (
    <form className="kb-lib__search" role="search" onSubmit={submit}>
      <Icon.Search aria-hidden />
      <input
        type="search"
        enterKeyHint="search"
        value={q}
        onChange={(e) => setQ(e.target.value)}
        placeholder="Search documents"
        aria-label="Search documents"
      />
      <button type="submit" className="kb-lib__btn">
        Search
      </button>
    </form>
  );
}

// The top of the Library: its name and its corpus, one filled button (Add), the field, then one row with the folders
// at the left and Filter and View at the right. On a phone Add floats over the tab bar, Filter is an icon beside the
// title, and what View holds is in the "..." with the page's other verbs.
export default function LibraryHead({
  kb,
  meta,
  phone,
  lists,
  filters,
  density,
  onDensity,
  actions,
  children,
}: {
  kb: string | null;
  meta: string;
  phone: boolean;
  /** false on a view that is not a list of documents: no field and no filter there. */
  lists: boolean;
  /** How many filters are in force; the Filter button says it. */
  filters: number;
  density: Density;
  onDensity: (d: Density) => void;
  actions: LibraryAction[];
  /** The left side of the tools row: the folders, or the path of the open one. */
  children?: ReactNode;
}) {
  const [filterOpen, setFilterOpen] = useState(false);
  const [viewOpen, setViewOpen] = useState(false);
  // Reading lists and notes have no door in the menu: this is their one link, on both screens.
  const listsHref = withKb("/lists", useNavKb());
  const filterName = filters > 0 ? `Filter, ${filters} in force` : "Filter";

  const filter = lists && (
    <Panel
      id="kb-lib-filter"
      title="Filter"
      open={filterOpen}
      onClose={() => setFilterOpen(false)}
      phone={phone}
      wide
      trigger={
        phone ? (
          <IconBtn
            className="kb-lib__icon"
            label="Filter"
            badge={filters || undefined}
            icon={<Icon.Filter aria-hidden />}
            aria-haspopup="dialog"
            aria-expanded={filterOpen}
            onClick={() => setFilterOpen(!filterOpen)}
          />
        ) : (
          <button
            type="button"
            className="kb-lib__btn"
            aria-label={filterName}
            aria-haspopup="dialog"
            aria-expanded={filterOpen}
            onClick={() => setFilterOpen(!filterOpen)}
          >
            <Icon.Filter aria-hidden />
            Filter{filters > 0 ? ` (${filters})` : ""}
          </button>
        )
      }
    >
      <FilterPanel />
    </Panel>
  );

  const view = <ViewPanel density={density} onDensity={onDensity} onDone={() => setViewOpen(false)} />;

  const add = (
    <button type="button" className={phone ? "kb-lib__add kb-lib__add--float" : "kb-lib__add"} data-kb-act="capture" onClick={addDocument}>
      <Icon.Plus aria-hidden />
      Add
    </button>
  );

  return (
    <div className="kb-lib__head">
      <PageHeader
        size="title"
        title="Library"
        meta={meta}
        actions={
          phone ? (
            <>
              {filter}
              <Panel
                id="kb-lib-more"
                title="More"
                open={viewOpen}
                onClose={() => setViewOpen(false)}
                phone
                trigger={
                  <IconBtn
                    className="kb-lib__icon"
                    label="More"
                    icon={<Icon.More aria-hidden />}
                    aria-haspopup="dialog"
                    aria-expanded={viewOpen}
                    onClick={() => setViewOpen(true)}
                  />
                }
              >
                {actions.map((a) => (
                  <button
                    key={a.id}
                    type="button"
                    className={`kb-lib__pick kb-lib__pick--verb ${a.on ? "is-on" : ""}`}
                    aria-pressed={a.on}
                    data-kb-act={a.id}
                    onClick={() => {
                      setViewOpen(false);
                      a.onSelect();
                    }}
                  >
                    {a.icon}
                    {a.label}
                  </button>
                ))}
                <Link className="kb-lib__pick kb-lib__pick--verb" to={listsHref} onClick={() => setViewOpen(false)}>
                  <Icon.Tasks aria-hidden />
                  Lists and notes
                </Link>
                {view}
              </Panel>
            </>
          ) : (
            <>
              <Link className="kb-lib__quiet" to={listsHref}>
                Lists and notes
              </Link>
              {actions.length > 0 && (
                <Menu
                  align="end"
                  trigger={{ label: "More", className: "kb-lib__icon", icon: <Icon.More aria-hidden /> }}
                  items={actions.map((a) => ({
                    id: a.id,
                    label: a.label,
                    icon: a.on ? <Icon.Check /> : a.icon,
                    attrs: {
                      "data-kb-act": a.id,
                      ...(a.on === undefined ? {} : { role: "menuitemcheckbox", "aria-checked": String(a.on) }),
                    },
                    onSelect: a.onSelect,
                  }))}
                />
              )}
              {add}
            </>
          )
        }
      />
      {lists && <DocumentSearch kb={kb} />}
      {(!phone || children) && (
        <div className="kb-lib__tools">
          <div className="kb-lib__where">{children}</div>
          {!phone && (
            <>
              {filter}
              <Panel
                id="kb-lib-view"
                title="View"
                open={viewOpen}
                onClose={() => setViewOpen(false)}
                phone={false}
                trigger={
                  <button
                    type="button"
                    className="kb-lib__btn"
                    aria-haspopup="dialog"
                    aria-expanded={viewOpen}
                    onClick={() => setViewOpen(!viewOpen)}
                  >
                    <Icon.List aria-hidden />
                    View
                  </button>
                }
              >
                {view}
              </Panel>
            </>
          )}
        </div>
      )}
      {phone && add}
    </div>
  );
}
