import { useState } from "react";
import { ListsTabs } from "../components/nav/SectionTabs";
import LibraryBack from "../components/nav/LibraryBack";
import ContinueCard from "../components/lists/ContinueCard";
import type { ListSummary } from "../api/client";
import { useDocumentKb } from "../hooks/useDocumentKb";
import { useKbs } from "../hooks/useKbs";
import { useLists } from "../hooks/useLists";
import { useDocumentTitle } from "../hooks/useDocumentTitle";
import ListCard from "../components/lists/ListCard";
import { SaveInOptions } from "../components/SaveIn";
import { Icon } from "@kb/ui/icons";
import { IconBtn } from "@kb/ui/IconBtn";
import { LoadingRows } from "@kb/ui/LoadingRows";
import { StateCard } from "@kb/ui/StateCard";
import { useIsMobile } from "../hooks/useIsMobile";
import { documentCorpora, offeredKb } from "../lib/corpora";
import { useProjectHere } from "../lib/projectHere";
import { isLastList } from "../lib/lastList";
import { toast } from "../lib/toast";

// RL-track (v0.18) — /lists index: the next document of the list used last,
// then every reading list across the fleet's kbs as one short list of rows,
// pinned first, archived collapsed. Lives on the ["lists"] cache entry (and the
// ["list"] one of that list); the SSE bridge keeps it fresh.

function NewListForm({
  onCreate,
}: {
  onCreate: (kb: string, title: string) => Promise<void>;
}) {
  const [title, setTitle] = useState("");
  const [kb, setKb] = useState<string>("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  // The kb selector offers the corpora that hold documents, and only renders
  // when there is more than one; a single one is picked automatically.
  const { data: allKbs } = useKbs();
  const documentKb = useDocumentKb();
  const at = useProjectHere();
  const kbs = documentCorpora(allKbs ?? []);
  const effectiveKb = offeredKb(kbs, kb || documentKb);

  const submit = async () => {
    const t = title.trim();
    if (!t || !effectiveKb || busy) return;
    setBusy(true);
    setError(null);
    try {
      await onCreate(effectiveKb, t);
      setTitle("");
    } catch (e) {
      setError(String(e));
    } finally {
      setBusy(false);
    }
  };

  return (
    <div className="kb-lists__new">
      <input
        type="text"
        className="kb-lists__new-title"
        placeholder="New reading list…"
        value={title}
        onChange={(e) => setTitle(e.target.value)}
        onKeyDown={(e) => {
          if (e.key === "Enter") void submit();
        }}
        aria-label="new list title"
        autoFocus
      />
      {kbs.length > 1 && (
        <select
          className="kb-lists__new-kb"
          value={effectiveKb}
          onChange={(e) => setKb(e.target.value)}
          aria-label="kb for the new list"
        >
          <SaveInOptions rows={kbs} at={at} />
        </select>
      )}
      <button
        type="button"
        className="kb-lists__new-btn"
        onClick={() => void submit()}
        disabled={!title.trim() || !effectiveKb || busy}
      >
        Create
      </button>
      {error && (
        <span className="kb-lists__new-err" role="alert">
          {error}
        </span>
      )}
    </div>
  );
}

function Rows({
  lists,
  onPin,
  onArchive,
}: {
  lists: ListSummary[];
  onPin: (l: ListSummary, pinned: boolean) => void;
  onArchive: (l: ListSummary, archived: boolean) => void;
}) {
  if (lists.length === 0) return null;
  return (
    <div className="kb-lists__rows">
      {lists.map((l) => (
        <ListCard key={`${l.kb}/${l.id}`} list={l} onPin={onPin} onArchive={onArchive} />
      ))}
    </div>
  );
}

export default function ListsRoute() {
  const { pinned, active, archived, loading, error, create, setPinned, setArchived, refresh } =
    useLists();
  useDocumentTitle("Reading lists");
  const isMobile = useIsMobile();
  const [newOpen, setNewOpen] = useState(false);

  const failed = (e: unknown) => {
    toast.err(e instanceof Error ? e.message : String(e));
  };
  const onPin = (l: ListSummary, v: boolean) => void setPinned(l, v).catch(failed);
  const onArchive = (l: ListSummary, v: boolean) => void setArchived(l, v).catch(failed);

  // Pinned first, then as the daemon orders them.
  const listed = [...pinned, ...active];
  const unfinished = listed.filter((l) => l.entry_count > 0 && l.read_count < l.entry_count);
  const current = unfinished.find(isLastList) ?? unfinished[0];

  return (
    <div className="kb-page kb-lists" data-testid="lists-view">
      <LibraryBack />
      <ListsTabs />
      <header className="kb-lists__head">
        <h1 className="kb-lists__title">Reading lists</h1>
        {isMobile ? (
          <IconBtn
            label={newOpen ? "close new list" : "New reading list"}
            icon={newOpen ? <Icon.X aria-hidden="true" /> : <Icon.Plus aria-hidden="true" />}
            testId="lists-new-toggle"
            className="kb-triage-ibtn"
            aria-expanded={newOpen}
            onClick={() => setNewOpen((v) => !v)}
          />
        ) : (
          <button
            type="button"
            className="kb-lists__quiet"
            data-testid="lists-new-toggle"
            aria-expanded={newOpen}
            onClick={() => setNewOpen((v) => !v)}
          >
            New list
          </button>
        )}
      </header>
      {newOpen && (
        <NewListForm
          onCreate={async (kb, title) => {
            await create(kb, title);
            setNewOpen(false);
          }}
        />
      )}
      {error && (
        <StateCard
          kind="degraded"
          title="The reading lists could not be loaded"
          reason={error}
          actions={[{ label: "Try again", onClick: refresh }]}
        />
      )}
      {loading && <LoadingRows rows={3} rowHeight="58px" label="Loading reading lists" />}
      {!loading && !error && listed.length + archived.length === 0 && (
        <StateCard
          kind="empty"
          icon={<Icon.Tasks />}
          title="No reading lists yet"
          reason="A list keeps documents in the order you want to read them. Open a document and choose Add to list."
          cli={'kb list create "Title"'}
        />
      )}
      {current && <ContinueCard list={current} />}
      <Rows lists={listed} onPin={onPin} onArchive={onArchive} />
      {archived.length > 0 && (
        <details className="kb-lists__archived">
          <summary className="kb-lists__section-title">
            Archived ({archived.length})
          </summary>
          <Rows lists={archived} onPin={onPin} onArchive={onArchive} />
        </details>
      )}
    </div>
  );
}
