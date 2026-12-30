import { useEffect, useState } from "react";
import { LoadingRows } from "@kb/ui/LoadingRows";
import type { SearchMode } from "../../api/client";
import { useTagsState } from "../../hooks/useTags";
import { NO_MODEL_REASON, SEARCH_WAYS } from "../../lib/searchControls";
import { defaultSearchDir, SEARCH_SORTS, type SearchSort } from "../../lib/searchSort";
import { Check, CONTAINS, FolderChoice, OneOf, Section } from "../library/FilterPanel";
import ListPicker from "./rail/ListPicker";
import SessionPicker from "./rail/SessionPicker";
import TagFilter from "./rail/TagFilter";
import TemporalScrubber from "./TemporalScrubber";

// What is behind the "Filter" button of Search: the Library's surface and the Library's first four (Folder, Tags,
// Read, Date), then everything else one step further. The server's words are the search route's own (`since=week`,
// `read=unread`), which are not the Library's. Every choice is written to the address at once and the panel stays open.

const READ_STATES = [
  { value: "", label: "All" },
  { value: "unread", label: "Not read" },
  { value: "in_progress", label: "Reading" },
  { value: "read", label: "Read" },
];

const DATES = [
  { value: "day", label: "Last day" },
  { value: "week", label: "Last week" },
  { value: "month", label: "Last month" },
  { value: "year", label: "Last year" },
  { value: "", label: "Any time" },
];

export const EXACT: readonly { key: "category" | "status" | "severity"; label: string }[] = [
  { key: "category", label: "Category" },
  { key: "status", label: "Status" },
  { key: "severity", label: "Severity" },
];

export type SearchFilterProps = {
  /** The corpus the page is in; undefined on a search that starts in none, where folders, tags, lists and sessions
   *  (which belong to one corpus) are left out. */
  kb: string | undefined;
  params: URLSearchParams;
  mode: SearchMode;
  noModel: boolean;
  sort: SearchSort;
  set: (key: string, value: string | null) => void;
  setMany: (patch: Record<string, string | null>) => void;
};

const csv = (v: string | null): string[] => (v ?? "").split(",").filter(Boolean);
const joined = (s: ReadonlySet<string>): string | null => (s.size > 0 ? [...s].join(",") : null);

export default function SearchFilter({ kb, params, mode, noModel, sort, set, setMany }: SearchFilterProps) {
  const get = (k: string) => params.get(k) ?? "";
  const include = new Set(csv(params.get("tags")));
  const exclude = new Set(csv(params.get("exclude_tags")));
  const contains = new Set(csv(params.get("caps")));
  const { tags, loading } = useTagsState(kb);
  // The list of sessions is long and hardly ever wanted: it is read when it is asked for.
  const [sessions, setSessions] = useState(get("session") !== "");
  const exact = EXACT.filter((e) => get(e.key) !== "").length;
  const unix = (k: string) => (get(k) === "" || !Number.isFinite(Number(get(k))) ? null : Number(get(k)));
  const [from, to] = [unix("read_from"), unix("read_to")];
  const during = from !== null || to !== null ? 1 : 0;
  const list = get("list") !== "" ? 1 : 0;
  const session = get("session") !== "" ? 1 : 0;
  const ordered = sort !== "relevance" ? 1 : 0;
  const usualDir = defaultSearchDir(sort);
  const turned = get("dir") !== "" && get("dir") !== usualDir;
  const further = ordered + contains.size + exact + during + list + session;

  // A tag goes round: only these, not these, no matter. Both lists change in one navigation.
  const cycleTag = (name: string) => {
    if (include.delete(name)) exclude.add(name);
    else if (!exclude.delete(name)) include.add(name);
    setMany({ tags: joined(include), exclude_tags: joined(exclude) });
  };
  const flipContains = (key: string) => {
    if (!contains.delete(key)) contains.add(key);
    set("caps", joined(contains));
  };

  return (
    <div className="kb-side" role="group" aria-label="filters">
      {kb && (
        <>
          <Section id="folder" title="Folder" active={get("folder") ? 1 : 0} open>
            <FolderChoice />
          </Section>
          <Section id="tags" title="Tags" active={include.size + exclude.size}>
            {loading ? (
              <LoadingRows rows={8} rowHeight="27px" label="Loading tags" />
            ) : (
              <TagFilter tags={tags} include={include} exclude={exclude} onCycle={cycleTag} />
            )}
          </Section>
        </>
      )}
      <Section id="read" title="Read" active={get("read") ? 1 : 0} open>
        <OneOf options={READ_STATES} value={get("read")} onPick={(v) => set("read", v || null)} />
      </Section>
      <Section id="date" title="Date" active={get("since") ? 1 : 0} open>
        <OneOf options={DATES} value={get("since")} onPick={(v) => setMany({ since: v || null, ...(v ? {} : { since_field: null }) })} />
        {get("since") && (
          <Check
            on={get("since_field") === "created"}
            label="By the day it was made, not the last change"
            onFlip={() => set("since_field", get("since_field") === "created" ? null : "created")}
          />
        )}
      </Section>

      <Section id="more" title="More filters" active={further}>
        <Section id="search-order" title="Order" active={ordered} open>
          <OneOf
            options={SEARCH_SORTS.map((s) => ({ value: s.key, label: s.label }))}
            value={sort}
            onPick={(v) => setMany({ sort: v === "relevance" ? null : v, dir: null })}
          />
          {ordered > 0 && (
            <Check
              on={turned}
              label="The other way round"
              onFlip={() => set("dir", turned ? null : usualDir === "asc" ? "desc" : "asc")}
            />
          )}
        </Section>
        <Section id="search-way" title="Way of searching" open>
          {noModel ? (
            <p className="kb-side__empty">{NO_MODEL_REASON}</p>
          ) : (
            <OneOf options={[...SEARCH_WAYS]} value={mode} onPick={(v) => set("mode", v === "hybrid" ? null : v)} />
          )}
        </Section>
        <Section id="contains" title="Contains" active={contains.size}>
          {CONTAINS.map((c) => (
            <Check key={c.key} on={contains.has(c.key)} label={c.label} onFlip={() => flipContains(c.key)} />
          ))}
        </Section>
        <Section id="search-during" title="Read during" active={during}>
          <TemporalScrubber
            from={from}
            to={to}
            onChange={(f, t) => setMany({ read_from: f === null ? null : String(f), read_to: t === null ? null : String(t) })}
          />
        </Section>
        {kb && (
          <>
            <Section id="search-list" title="Reading list" active={list}>
              <ListPicker activeKb={kb} value={get("list")} onSelect={(id) => set("list", id)} />
            </Section>
            <Section id="search-session" title="Session" active={session}>
              {sessions ? (
                <SessionPicker activeKb={kb} value={get("session")} onSelect={(id) => set("session", id)} />
              ) : (
                <button type="button" className="kb-side__more" onClick={() => setSessions(true)}>
                  Choose a session
                </button>
              )}
            </Section>
          </>
        )}
        <Section id="search-exact" title="Exact values" active={exact}>
          {EXACT.map((e) => (
            <ExactValue key={e.key} label={e.label} value={get(e.key)} onCommit={(v) => set(e.key, v || null)} />
          ))}
        </Section>
      </Section>
    </div>
  );
}

/** A value the corpus knows by its exact name. It is applied on Enter or when the field is left, not at every letter. */
function ExactValue({ label, value, onCommit }: { label: string; value: string; onCommit: (next: string) => void }) {
  const [draft, setDraft] = useState(value);
  useEffect(() => setDraft(value), [value]);
  const commit = () => {
    if (draft.trim() !== value) onCommit(draft.trim());
  };
  return (
    <input
      type="text"
      className="kb-search-rail__input"
      placeholder={label}
      aria-label={`${label}, exact value`}
      value={draft}
      onChange={(e) => setDraft(e.target.value)}
      onKeyDown={(e) => {
        if (e.key === "Enter") commit();
      }}
      onBlur={commit}
    />
  );
}
