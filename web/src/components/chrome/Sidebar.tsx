import { useState, type ReactNode } from "react";
import { Disclosure } from "@kb/ui/Disclosure";
import { LoadingRows } from "@kb/ui/LoadingRows";
import type { FolderNode } from "../../api/client";
import { useActiveKb } from "../../hooks/useActiveKb";
import { useFacets } from "../../hooks/useFacets";
import { useFoldersState } from "../../hooks/useFolders";
import { useIsMobile } from "../../hooks/useIsMobile";
import { useKbs } from "../../hooks/useKbs";
import { useTagsState } from "../../hooks/useTags";
import { useUrl } from "../../hooks/useUrl";
import { kindOf } from "../../lib/corpora";
import { DRAFT_TAG } from "../../lib/draft";
import { galleryUrl } from "../../lib/galleryUrl";
import FolderTree from "../FolderTree";

// v0.10 D4 — refined-cartographic Sidebar.
//
// Replaces v0.6 LeftRail. Same data sources (tags / folders /
// capabilities / date), but a tighter monospace look with explicit
// section headers, tag color dots, folder chevrons, and a date segment
// segmented control. The tag color seed + FolderTree component carry
// forward unchanged; only the chrome around them is new.
//
// X1 retires the old LeftRail file once every consumer (gallery,
// memory, stale-anchors) has switched to <Sidebar/>.
//
// DK-LIB-A — on desktop every section is a `Disclosure` (Tags and Folders open,
// the other six closed, each remembering its state, with a count badge), the
// tags are capped at 12 behind an "N more" button, and all four fetches (kbs,
// tags, folders, categories) ride the shared TanStack hooks, the active kb
// coming from `useActiveKb` (#23, #33). A phone shows the same sections flat,
// as before: the rail is inside its filter sheet there.

const CAP_LIST: { key: string; label: string }[] = [
  { key: "svg", label: "visual / svg" },
  { key: "interactive", label: "interactive" },
  { key: "longread", label: "long-read" },
  { key: "code", label: "code-heavy" },
];

const DATE_LIST: { value: string; label: string }[] = [
  { value: "7d", label: "7d" },
  { value: "30d", label: "30d" },
  { value: "all", label: "all" },
];

// W1.gallery — the antilibrary read-state filter, riding the server's
// `read=` gate (W1.A; grammar golden-pinned in lib/galleryUrl.ts). Only
// these three states surface as chips (a bare "unread" chip wasn't asked
// for in the design — the URL param still accepts it directly).
const READING_LIST: { value: string; label: string }[] = [
  { value: "", label: "all" },
  { value: "never-opened", label: "never opened" },
  { value: "in_progress", label: "in progress" },
  { value: "read", label: "read" },
  // OL IDEA2 — modified after your last visit in the reader (web opens only).
  { value: "changed", label: "changed since visit" },
];

function hueFromSeed(seed: number): number {
  return seed % 360;
}

/// Tags drawn before the "N more" button (desktop only; an active tag is never hidden).
export const TAG_CAP = 12;

function countNodes(nodes: FolderNode[]): number {
  return nodes.reduce((n, f) => n + 1 + countNodes(f.children), 0);
}

/// One rail section: a `Disclosure` on desktop, the old heading plus rows on a phone.
function Section({
  phone,
  id,
  title,
  count,
  open,
  children,
}: {
  phone: boolean;
  id: string;
  title: string;
  count?: number | string;
  open?: boolean;
  children: ReactNode;
}) {
  if (phone) {
    return (
      <>
        <div className="kb-side__sect">{title}</div>
        {children}
      </>
    );
  }
  return (
    <Disclosure className="kb-side__disc" title={title} count={count} defaultOpen={open} storageKey={`kb:rail:${id}`}>
      {children}
    </Disclosure>
  );
}

export default function Sidebar() {
  const { params, set } = useUrl();
  const phone = useIsMobile();
  const kbsQuery = useKbs();
  const kbs = kbsQuery.data ?? [];
  const activeKb = useActiveKb();
  const activeKbSummary = kbs.find((k) => k.name === activeKb);
  const { tags, loading: tagsLoading } = useTagsState(activeKb ?? undefined);
  const { folders, loading: foldersLoading } = useFoldersState(activeKb);
  // Until the lists are here their room is kept, or every section below them would jump. A daemon without a knowledge
  // base has nothing on its way.
  const known = activeKb !== null || kbsQuery.isPending;
  const categories = useFacets(activeKb);
  const [allTags, setAllTags] = useState(false);

  const activeTags = new Set(
    (params.get("tags") || "").split(",").filter(Boolean),
  );
  const activeCaps = new Set(
    (params.get("caps") || "").split(",").filter(Boolean),
  );
  const activeSince = params.get("since") || "all";
  const activeFolder = params.get("folder") || null;
  const activeCategory = params.get("category") || null;
  const indexOnly = params.get("index") === "1";
  const activeRead = params.get("read") || "";
  // W2.8 — capture-to-draft (zero-daemon version; lib/draft.ts). The rail
  // already fetches every tag's count through the shared tags hook; the draft chip just
  // reads the one bucket named `draft`, so it costs no extra request.
  const draftTag = tags.find((t) => t.name === DRAFT_TAG);

  const toggleTag = (name: string) => {
    const next = new Set(activeTags);
    if (next.has(name)) next.delete(name);
    else next.add(name);
    set("tags", next.size ? [...next].join(",") : null);
  };

  const toggleCap = (k: string) => {
    const next = new Set(activeCaps);
    if (next.has(k)) next.delete(k);
    else next.add(k);
    set("caps", next.size ? [...next].join(",") : null);
  };

  // v0.22 — category is single-select (a doc has one kb-category): clicking
  // the active value clears the filter, any other value replaces it.
  const toggleCategory = (value: string) => {
    set("category", activeCategory === value ? null : value);
  };

  // Desktop caps the tag list; an ACTIVE tag past the cap stays visible so a filter is never hidden.
  const shownTags =
    phone || allTags ? tags : tags.filter((t, i) => i < TAG_CAP || activeTags.has(t.name));
  const hiddenTags = tags.length - shownTags.length;

  return (
    <aside className="kb-side" aria-label="filters">
      <Section phone={phone} id="tags" title="Tags" count={tags.length || undefined} open>
        {tagsLoading && known ? (
          <LoadingRows rows={TAG_CAP + 1} rowHeight="26px" label="Loading tags" />
        ) : tags.length === 0 ? (
          <div className="kb-side__empty" role="status">
            no tags yet
          </div>
        ) : (
          shownTags.map((t) => (
            <div
              key={t.name}
              className={`kb-side__row ${activeTags.has(t.name) ? "on" : ""}`}
              role="button"
              tabIndex={0}
              onClick={() => toggleTag(t.name)}
              onKeyDown={(e) => {
                if (e.key === "Enter" || e.key === " ") {
                  e.preventDefault();
                  toggleTag(t.name);
                }
              }}
              aria-pressed={activeTags.has(t.name)}
            >
              <span
                className="kb-side__dot"
                style={{ background: `hsl(${hueFromSeed(t.color_seed)}, 64%, 64%)` }}
                aria-hidden
              />
              <span className="kb-side__name">{t.name}</span>
              <span className="kb-side__ct">{t.count}</span>
            </div>
          ))
        )}
        {hiddenTags > 0 && (
          <button type="button" className="kb-side__more" onClick={() => setAllTags(true)}>
            {hiddenTags} more
          </button>
        )}
      </Section>

      <Section phone={phone} id="folders" title="Folders" count={folders.length ? countNodes(folders) : undefined} open>
        {/* FolderTree carries forward unchanged — same data model + class
         * names. The section header above visually wraps it; the
         * tree's existing rules still apply. */}
        <div className="kb-side__folders">
          {foldersLoading && known ? (
            <LoadingRows rows={14} rowHeight="27px" label="Loading folders" />
          ) : (
            <FolderTree nodes={folders} active={activeFolder} onSelect={(p) => set("folder", p)} />
          )}
        </div>
      </Section>

      {categories.length > 0 && (
        <Section phone={phone} id="category" title="Category" count={categories.length}>
          {categories.map((c) => (
            <div
              key={c.value}
              className={`kb-side__row ${activeCategory === c.value ? "on" : ""}`}
              role="button"
              tabIndex={0}
              onClick={() => toggleCategory(c.value)}
              onKeyDown={(e) => {
                if (e.key === "Enter" || e.key === " ") {
                  e.preventDefault();
                  toggleCategory(c.value);
                }
              }}
              aria-pressed={activeCategory === c.value}
            >
              <span className="kb-side__dot kb-side__dot--none" aria-hidden />
              <span className="kb-side__name">{c.value}</span>
              <span className="kb-side__ct">{c.count}</span>
            </div>
          ))}
        </Section>
      )}

      {/* A closed section badges its ACTIVE filters (not an item count), so a filter is never invisible. */}
      <Section phone={phone} id="capabilities" title="Capabilities" count={activeCaps.size || undefined}>
        {CAP_LIST.map((c) => (
          <label
            key={c.key}
            className={`kb-side__chk ${activeCaps.has(c.key) ? "on" : ""}`}
          >
            <input
              type="checkbox"
              checked={activeCaps.has(c.key)}
              onChange={() => toggleCap(c.key)}
              aria-label={c.label}
            />
            <i aria-hidden />
            <span>{c.label}</span>
          </label>
        ))}
      </Section>

      <Section phone={phone} id="index" title="Index" count={indexOnly ? 1 : undefined}>
        <label className={`kb-side__chk ${indexOnly ? "on" : ""}`}>
          <input
            type="checkbox"
            checked={indexOnly}
            onChange={() => set("index", indexOnly ? null : "1")}
            aria-label="index pages only"
          />
          <i aria-hidden />
          <span>index pages only</span>
        </label>
      </Section>

      <Section phone={phone} id="date" title="Date" count={activeSince !== "all" ? 1 : undefined}>
        <div className="kb-side__dates">
          {DATE_LIST.map((d) => (
            <button
              key={d.value}
              type="button"
              className={activeSince === d.value ? "on" : ""}
              onClick={() => set("since", d.value === "all" ? null : d.value)}
              aria-pressed={activeSince === d.value}
            >
              {d.label}
            </button>
          ))}
        </div>
      </Section>

      {/* W1.gallery — antilibrary read-state filter. "never opened" is
       * framed as a research reserve (gallery.tsx's antilibrary-note header),
       * never a backlog/guilt trip — see the calm-computing contract. */}
      <Section phone={phone} id="reading" title="Reading" count={activeRead ? 1 : undefined}>
        <div className="kb-side__dates">
          {READING_LIST.map((r) => (
            <button
              key={r.value || "all"}
              type="button"
              className={activeRead === r.value ? "on" : ""}
              onClick={() => set("read", r.value || null)}
              aria-pressed={activeRead === r.value}
              title={
                r.value === "never-opened"
                  ? "your research reserve — not opened yet"
                  : r.value === "changed"
                    ? "modified after your last visit in the reader (agent reads don't count)"
                    : undefined
              }
            >
              {r.label}
            </button>
          ))}
        </div>
      </Section>

      {/* W2.8 — quick jump to the draft view (see lib/draft.ts). Hidden
       * entirely at zero — a staging count, never a standing backlog badge.
       * CaptureSheet's "save as draft" checkbox stamps the tag; the
       * existing tags editor clears it (files the draft). */}
      {draftTag && draftTag.count > 0 && (
        <a
          className="kb-side__draftlink"
          href={galleryUrl(activeKb, { tags: [DRAFT_TAG] })}
          title="artifacts captured as drafts — not yet filed"
        >
          <span>Drafts ({draftTag.count})</span>
        </a>
      )}

      {/* L9 — quick jump to a per-kb memory view. Only shown when the
       * active kb holds documents (a memory corpus IS the memory view's
       * data source; linking to itself is meaningless). The /memory page reads `?kb=` and filters via
       * the new `for_kb` recall param. */}
      {activeKbSummary && kindOf(activeKbSummary) === "documents" && (
        <Section phone={phone} id="memory" title="Memory">
          <a
            className="kb-side__memlink"
            href={`/memory?kb=${encodeURIComponent(activeKbSummary.name)}`}
            title={`memories visible to ${activeKbSummary.name}`}
          >
            <span>memories for {activeKbSummary.name} →</span>
          </a>
        </Section>
      )}

      <div className="kb-side__foot">
        {activeKbSummary ? (
          <span>{activeKbSummary.doc_count.toLocaleString()} artifacts</span>
        ) : (
          <span>{known ? "" : "no knowledge base"}</span>
        )}
      </div>
    </aside>
  );
}
