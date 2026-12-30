import { useEffect, useId, useRef, useState } from "react";
import { skipToken, useQuery } from "@tanstack/react-query";
import { Link } from "react-router-dom";
import { Icon } from "@kb/ui/icons";
import { PanelFold, PanelSection } from "@kb/ui/SidePanel";
import { fetchTags, type DocSummary } from "../../api/client";
import type { ReadingSummary } from "../../api/reading";
import { useFacetCounts } from "../../hooks/useFacetCounts";
import type { MetaEdit } from "../../hooks/useMetaEdit";
import { knownIdentity } from "../../hooks/useArtifactHost";
import { useArtifactSessions } from "../../hooks/useSessions";
import { recordsReadingKey, type ReadMarkControl } from "../../hooks/useReadMark";
import { slugifyTag, tagColor, tagsFor } from "../../lib/derive";
import type { TocHeading } from "../../lib/frameMessages";
import { galleryUrl } from "../../lib/galleryUrl";
import Passport, { DocFacts } from "./Passport";
import ReadingLine from "./ReadingLine";
import TopicsSection from "./TopicsSection";
import WrittenByLine from "./WrittenByLine";

/** Words in a minute, for the estimated reading time. */
const WPM = 240;

// The common kb-category values, offered while typing. Any other is accepted.
const CATEGORY_SUGGESTIONS = ["notes", "research", "review", "design", "reference", "memory-user"];

export type AboutTabProps = {
  kb: string;
  doc: DocSummary;
  /** The phone's sheet: reading and the contents come first. */
  phone: boolean;
  isSession: boolean;
  meta: MetaEdit;
  /** False for the second of two documents: its tags and category are only shown. */
  canEdit: boolean;
  progress?: { pct: number; isDone: boolean };
  summary?: ReadingSummary | null;
  readMark?: ReadMarkControl | null;
  contents: readonly TocHeading[];
  section: string | null;
  onJump: (id: string) => void;
};

export default function AboutTab(p: AboutTabProps) {
  const { kb, doc, phone } = p;
  const counts = useFacetCounts(kb);
  const records = useQuery<boolean>({ queryKey: recordsReadingKey(kb), queryFn: skipToken });
  const [details, setDetails] = useState(false);
  // A document kept from the folder of a session (KEEPPLANS): its place says so before any answer, and the answer
  // says it where the place is not known.
  const { writtenBy } = useArtifactSessions(p.isSession ? null : kb, doc.id);
  const copy =
    writtenBy?.how === "kept" ||
    (knownIdentity()?.terminal?.files?.kb === kb && doc.source_relative.startsWith("kept/"));
  const what = (
    <PanelSection title="This document">
      <p className="kb-pinsp__doc-title">{doc.title}</p>
      {doc.summary && <p className="kb-pinsp__doc-summary">{doc.summary}</p>}
      <Passport kb={kb} doc={doc} categoryCount={doc.kb_category ? counts.category(doc.kb_category) : undefined} />
      {!p.isSession && <WrittenByLine kb={kb} artifactId={doc.id} />}
      {copy && <p className="kb-panel__hint">This is a copy. The file in the folder may have changed since.</p>}
    </PanelSection>
  );
  return (
    <>
      {!phone && what}
      <ReadingLine
        readMin={doc.word_count ? Math.max(1, Math.round(doc.word_count / WPM)) : null}
        progress={p.progress}
        summary={p.summary}
        readMark={p.readMark}
        waiting={records.data !== false}
        sections={p.contents}
        onJump={p.onJump}
      />
      {phone && <TopicsSection items={p.contents} activeId={p.section} onJump={p.onJump} />}
      {phone && what}
      <Tags kb={kb} doc={doc} meta={p.meta} canEdit={p.canEdit} countOf={counts.tag} />
      <PanelFold title="Details" testId="rail-details" open={details} onOpen={setDetails}>
        <DocFacts doc={doc} summary={p.summary} />
      </PanelFold>
    </>
  );
}

function Tags({
  kb,
  doc,
  meta,
  canEdit,
  countOf,
}: {
  kb: string;
  doc: DocSummary;
  meta: MetaEdit;
  canEdit: boolean;
  countOf: (tag: string) => number | undefined;
}) {
  const [editing, setEditing] = useState(false);
  const editorId = useId();
  const done = useRef<HTMLButtonElement>(null);
  const tags = tagsFor(doc);
  return (
    <PanelSection
      title="Tags"
      action={
        canEdit ? (
          <button
            ref={done}
            type="button"
            className="kb-panel__btn kb-panel__btn--quiet"
            data-kb-act="edit-tags"
            aria-expanded={editing}
            aria-controls={editing ? editorId : undefined}
            onClick={() => setEditing((e) => !e)}
          >
            {editing ? "Done" : "Edit tags"}
          </button>
        ) : undefined
      }
    >
      <div className="kb-pinsp__tags">
        {tags.length === 0 && <span className="kb-panel__hint">No tags.</span>}
        {tags.map((t) => {
          const n = countOf(t);
          return (
            <span key={t} className="kb-pinsp__tagchip" style={{ borderColor: tagColor(t) }}>
              <Link
                className="kb-pinsp__tagchip-link"
                to={galleryUrl(kb, { tags: [t] })}
                title={`documents tagged #${t}${n === undefined ? "" : ` (${n})`}`}
              >
                {t}
              </Link>
              <span className="kb-pinsp__tagchip-n" aria-hidden="true">
                {n ?? ""}
              </span>
              {editing && (
                <button
                  type="button"
                  className="kb-pinsp__tagx"
                  onClick={() => {
                    // The cross goes with its tag: the keyboard goes on from here.
                    done.current?.focus();
                    meta.removeTag(t);
                  }}
                  disabled={meta.tagBusy}
                  title={`remove ${t}`}
                  aria-label={`remove tag ${t}`}
                >
                  <Icon.X aria-hidden="true" />
                </button>
              )}
            </span>
          );
        })}
      </div>
      {editing && <MetaFields id={editorId} kb={kb} doc={doc} meta={meta} />}
      {!canEdit && <p className="kb-panel__hint">To edit these tags, open this document alone.</p>}
      {/* Under the tags and not in the editor: a save may fail after it was closed. */}
      {meta.error && (
        <p className="kb-panel__err" role="alert">
          {meta.error}
        </p>
      )}
    </PanelSection>
  );
}

function MetaFields({ id, kb, doc, meta }: { id: string; kb: string; doc: DocSummary; meta: MetaEdit }) {
  const [tag, setTag] = useState("");
  const [known, setKnown] = useState<string[]>([]);
  const [category, setCategory] = useState(doc.kb_category ?? "");
  // The saved value wins over what is in the field, also when a save was refused.
  useEffect(() => setCategory(doc.kb_category ?? ""), [doc.kb_category, meta.catRefused]);
  useEffect(() => {
    const ctl = new AbortController();
    fetchTags(kb, ctl.signal)
      .then((ts) => setKnown(ts.map((t) => t.name)))
      .catch(() => {
        /* the suggestions are best-effort */
      });
    return () => ctl.abort();
  }, [kb]);
  const add = () => {
    setTag("");
    meta.addTag(slugifyTag(tag));
  };
  return (
    <div className="kb-pinsp__edit" id={id}>
      <label>
        Add a tag
        <input
          className="kb-panel__field"
          type="text"
          list={`${id}-tags`}
          value={tag}
          // Not disabled: that would take the focus away after every tag.
          readOnly={meta.tagBusy}
          onChange={(e) => setTag(e.target.value)}
          onKeyDown={(e) => {
            if (e.key === "Enter" || e.key === ",") {
              e.preventDefault();
              add();
            }
          }}
          onBlur={() => {
            if (tag.trim()) add();
          }}
          aria-label="add tag"
        />
      </label>
      <datalist id={`${id}-tags`}>
        {known.map((t) => (
          <option key={t} value={t} />
        ))}
      </datalist>
      <label>
        Category
        <input
          className="kb-panel__field"
          type="text"
          list={`${id}-cats`}
          placeholder="none"
          value={category}
          readOnly={meta.catBusy}
          onChange={(e) => setCategory(e.target.value)}
          onKeyDown={(e) => {
            if (e.key === "Enter") {
              e.preventDefault();
              e.currentTarget.blur();
            }
          }}
          onBlur={() => meta.saveCategory(category)}
          aria-label="artifact category"
        />
      </label>
      <datalist id={`${id}-cats`}>
        {CATEGORY_SUGGESTIONS.map((c) => (
          <option key={c} value={c} />
        ))}
      </datalist>
    </div>
  );
}
