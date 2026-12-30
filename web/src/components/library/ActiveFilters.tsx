import { Icon } from "@kb/ui/icons";
import { useUrl } from "../../hooks/useUrl";
import { plainDay, NO_FILTERS } from "../../lib/library";

const csv = (v: string | null) => (v || "").split(",").filter(Boolean);

export const CONTAINS: Record<string, string> = {
  svg: "Contains drawings",
  code: "Contains code",
  interactive: "Contains things to click",
  longread: "A long text",
};
export const READ: Record<string, string> = {
  "never-opened": "Not opened",
  unread: "Not read",
  in_progress: "Reading",
  read: "Read",
  changed: "Changed since you read it",
};
const SINCE: Record<string, string> = { "7d": "Last 7 days", "30d": "Last 30 days" };

type Active = { key: string; label: string; off: Record<string, string | null> };

/** Every filter of the address in plain words, each with what takes it away. The folder is not one of them: the path above the list names it. */
export function activeFilters(params: URLSearchParams, nowMs: number): Active[] {
  const out: Active[] = [];
  const each = (param: string, label: (v: string) => string) => {
    const all = csv(params.get(param));
    for (const v of all) {
      out.push({ key: `${param}:${v}`, label: label(v), off: { [param]: all.filter((x) => x !== v).join(",") || null } });
    }
  };
  each("tags", (t) => (t === "draft" ? "Drafts" : `Tag: ${t}`));
  each("caps", (c) => CONTAINS[c] ?? c);
  const category = params.get("category");
  if (category) out.push({ key: "category", label: `Category: ${category}`, off: { category: null } });
  each("read", (r) => READ[r] ?? r);
  const since = params.get("since");
  if (since && since !== "all") out.push({ key: "since", label: SINCE[since] ?? since, off: { since: null } });
  const day = (k: string) => {
    const n = Number.parseInt(params.get(k) ?? "", 10);
    return Number.isFinite(n) ? plainDay(n, nowMs) : null;
  };
  const [from, to] = [day("from"), day("to")];
  if (from || to) {
    const label = from && to ? `Changed ${from} to ${to}` : from ? `Changed from ${from}` : `Changed until ${to}`;
    out.push({ key: "window", label, off: { from: null, to: null } });
  }
  if (params.get("index") === "1") out.push({ key: "index", label: "Index pages only", off: { index: null } });
  const ids = csv(params.get("ids")).length;
  if (ids > 0) out.push({ key: "ids", label: `${ids} chosen document${ids === 1 ? "" : "s"}`, off: { ids: null } });
  const q = params.get("q");
  if (q) out.push({ key: "q", label: q, off: { q: null } });
  return out;
}

// The filters in force, so the panel can stay closed; one press takes one away, "Clear filter" all of them.
export default function ActiveFilters({ nowMs, warnings }: { nowMs: number; warnings: string[] }) {
  const { params, setMany } = useUrl();
  const active = activeFilters(params, nowMs);
  if (active.length === 0) return null;
  return (
    <div className="kb-lib__active" role="group" aria-label="Filters in force">
      {active.map((f) => (
        <button key={f.key} type="button" className="kb-lib__chip is-on" aria-label={`Remove filter: ${f.label}`} onClick={() => setMany(f.off)}>
          {f.label}
          <Icon.X aria-hidden />
        </button>
      ))}
      <button type="button" className="kb-lib__clear" onClick={() => setMany(NO_FILTERS)}>
        Clear filter
      </button>
      {warnings.length > 0 && (
        <span className="kb-lib__warn" role="status">
          {warnings.join(". ")}
        </span>
      )}
    </div>
  );
}
