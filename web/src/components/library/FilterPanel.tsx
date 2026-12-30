import { useState, type ReactNode } from "react";
import { Disclosure } from "@kb/ui/Disclosure";
import { LoadingRows } from "@kb/ui/LoadingRows";
import { useActiveKb } from "../../hooks/useActiveKb";
import { useFacets } from "../../hooks/useFacets";
import { useFoldersState } from "../../hooks/useFolders";
import { useKbs } from "../../hooks/useKbs";
import { useTagsState } from "../../hooks/useTags";
import { useUrl } from "../../hooks/useUrl";
import { kindOf } from "../../lib/corpora";
import { DRAFT_TAG } from "../../lib/draft";
import { galleryUrl } from "../../lib/galleryUrl";
import FolderTree from "../FolderTree";

// What is behind the Library's "Filter" button: the same list on the computer (a panel under the button) and on a
// phone (a sheet). Folder, Tags, Read and Date first; the rest is one step further. Every choice is written to the
// address at once and the panel stays open, so several can be made in one go. All lists come from the shared hooks
// (#23), the corpus from `useActiveKb` (#33).

export const CONTAINS: { key: string; label: string }[] = [
  { key: "svg", label: "Drawings" },
  { key: "code", label: "Code" },
  { key: "interactive", label: "Things to click" },
  { key: "longread", label: "A long text" },
];

const DATES: { value: string; label: string }[] = [
  { value: "7d", label: "Last 7 days" },
  { value: "30d", label: "Last 30 days" },
  { value: "all", label: "Any time" },
];

// The server's `read=` states (golden-pinned in lib/galleryUrl.ts), in plain words. `changed` = modified after your
// last visit in the reader; an agent's reading does not count.
const READ_STATES: { value: string; label: string }[] = [
  { value: "", label: "All" },
  { value: "never-opened", label: "Not opened" },
  { value: "in_progress", label: "Reading" },
  { value: "read", label: "Read" },
  { value: "changed", label: "Changed since you read it" },
];

/// Tags drawn before the "N more" button (a tag in force is never hidden).
export const TAG_CAP = 12;

const csvSet = (v: string | null) => new Set((v || "").split(",").filter(Boolean));
const csvOf = (s: Set<string>) => (s.size ? [...s].join(",") : null);
function flipped(s: Set<string>, value: string): string | null {
  const next = new Set(s);
  if (!next.delete(value)) next.add(value);
  return csvOf(next);
}

/// One row that is on or off: a tag, a category.
function Choice({ on, name, count, dot, onFlip }: { on: boolean; name: string; count: number; dot?: string; onFlip: () => void }) {
  return (
    <button type="button" className={`kb-side__row ${on ? "on" : ""}`} aria-pressed={on} onClick={onFlip}>
      <span className={`kb-side__dot${dot ? "" : " kb-side__dot--none"}`} style={dot ? { background: dot } : undefined} aria-hidden />
      <span className="kb-side__name">{name}</span>
      <span className="kb-side__ct">{count}</span>
    </button>
  );
}

export function Check({ on, label, onFlip }: { on: boolean; label: string; onFlip: () => void }) {
  return (
    <label className={`kb-side__chk ${on ? "on" : ""}`}>
      <input type="checkbox" checked={on} onChange={onFlip} />
      <i aria-hidden />
      <span>{label}</span>
    </label>
  );
}

/// A few answers of which one is in force.
export function OneOf({ options, value, onPick }: { options: { value: string; label: string }[]; value: string; onPick: (v: string) => void }) {
  return (
    <div className="kb-side__dates">
      {options.map((o) => (
        <button key={o.value || "all"} type="button" className={value === o.value ? "on" : ""} aria-pressed={value === o.value} onClick={() => onPick(o.value)}>
          {o.label}
        </button>
      ))}
    </div>
  );
}

/// The badge of a section says how many of ITS filters are in force, so a closed section never hides one.
export function Section({ id, title, active, open, children }: { id: string; title: string; active?: number; open?: boolean; children: ReactNode }) {
  return (
    <Disclosure className="kb-side__disc" title={title} count={active || undefined} defaultOpen={open} storageKey={`kb:filter:${id}`}>
      {children}
    </Disclosure>
  );
}

/// The folders alone: also what the "+N" chip opens.
export function FolderChoice({ onPicked }: { onPicked?: () => void }) {
  const { params, setMany } = useUrl();
  const activeKb = useActiveKb();
  const { folders, loading } = useFoldersState(activeKb);
  return (
    <div className="kb-side__folders">
      {loading && activeKb !== null ? (
        <LoadingRows rows={8} rowHeight="27px" label="Loading folders" />
      ) : (
        <FolderTree
          nodes={folders}
          active={params.get("folder") || null}
          onSelect={(p) => {
            setMany({ folder: p, folder_exact: null });
            onPicked?.();
          }}
        />
      )}
    </div>
  );
}

export default function FilterPanel() {
  const { params, set } = useUrl();
  const kbs = useKbs().data ?? [];
  const activeKb = useActiveKb();
  const summary = kbs.find((k) => k.name === activeKb);
  const { tags, loading: tagsLoading } = useTagsState(activeKb ?? undefined);
  const categories = useFacets(activeKb);
  const [allTags, setAllTags] = useState(false);

  const activeTags = csvSet(params.get("tags"));
  const contains = csvSet(params.get("caps"));
  const category = params.get("category") || null;
  const indexOnly = params.get("index") === "1";
  const read = params.get("read") || "";
  const since = params.get("since") || "all";
  // The drafts are the documents with the plain tag `draft` (lib/draft.ts); the tag list already counts them.
  const drafts = tags.find((t) => t.name === DRAFT_TAG)?.count ?? 0;

  const shownTags = allTags ? tags : tags.filter((t, i) => i < TAG_CAP || activeTags.has(t.name));
  const hiddenTags = tags.length - shownTags.length;
  const furtherActive = (category ? 1 : 0) + contains.size + (indexOnly ? 1 : 0);

  return (
    <div className="kb-side" role="group" aria-label="filters">
      <Section id="folder" title="Folder" active={params.get("folder") ? 1 : 0} open>
        <FolderChoice />
      </Section>

      <Section id="tags" title="Tags" active={activeTags.size}>
        {tagsLoading && activeKb !== null ? (
          <LoadingRows rows={TAG_CAP + 1} rowHeight="26px" label="Loading tags" />
        ) : tags.length === 0 ? (
          <div className="kb-side__empty" role="status">
            No tags yet
          </div>
        ) : (
          shownTags.map((t) => (
            <Choice
              key={t.name}
              on={activeTags.has(t.name)}
              name={t.name}
              count={t.count}
              dot={`hsl(${t.color_seed % 360}, 64%, 64%)`}
              onFlip={() => set("tags", flipped(activeTags, t.name))}
            />
          ))
        )}
        {hiddenTags > 0 && (
          <button type="button" className="kb-side__more" onClick={() => setAllTags(true)}>
            {hiddenTags} more
          </button>
        )}
      </Section>

      <Section id="read" title="Read" active={read ? 1 : 0} open>
        <OneOf options={READ_STATES} value={read} onPick={(v) => set("read", v || null)} />
      </Section>

      <Section id="date" title="Date" active={since !== "all" ? 1 : 0} open>
        <OneOf options={DATES} value={since} onPick={(v) => set("since", v === "all" ? null : v)} />
      </Section>

      <Section id="more" title="More filters" active={furtherActive}>
        {categories.length > 0 && (
          <Section id="category" title="Category" active={category ? 1 : 0}>
            {/* A document has one category, so a second choice replaces the first. */}
            {categories.map((c) => (
              <Choice
                key={c.value}
                on={category === c.value}
                name={c.value}
                count={c.count}
                onFlip={() => set("category", category === c.value ? null : c.value)}
              />
            ))}
          </Section>
        )}
        <Section id="contains" title="Contains" active={contains.size} open>
          {CONTAINS.map((c) => (
            <Check key={c.key} on={contains.has(c.key)} label={c.label} onFlip={() => set("caps", flipped(contains, c.key))} />
          ))}
        </Section>
        <Check on={indexOnly} label="Index pages only" onFlip={() => set("index", indexOnly ? null : "1")} />
        {drafts > 0 && (
          <a className="kb-side__draftlink" href={galleryUrl(activeKb, { tags: [DRAFT_TAG] })}>
            Drafts ({drafts})
          </a>
        )}
        {summary && kindOf(summary) === "documents" && (
          <a className="kb-side__memlink" href={`/memory?kb=${encodeURIComponent(summary.name)}`}>
            Memories for {summary.name}
          </a>
        )}
      </Section>
    </div>
  );
}
