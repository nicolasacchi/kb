import { useState } from "react";
import { ListsTabs } from "../components/nav/SectionTabs";
import type { ListSummary } from "../api/client";
import { useDocumentKb } from "../hooks/useDocumentKb";
import { useKbs } from "../hooks/useKbs";
import { useLists } from "../hooks/useLists";
import { useDocumentTitle } from "../hooks/useDocumentTitle";
import ListCard from "../components/lists/ListCard";
import { Icon } from "@kb/ui/icons";
import { IconBtn } from "@kb/ui/IconBtn";
import { LoadingRows } from "@kb/ui/LoadingRows";
import { StateCard } from "@kb/ui/StateCard";
import { useIsMobile } from "../hooks/useIsMobile";
import { documentCorpora, offeredKb } from "../lib/corpora";
import { toast } from "../lib/toast";

// RL-track (v0.18) — /lists index: every reading list across the fleet's
// kbs, pinned first, archived collapsed. Lives entirely on the ["lists"]
// cache entry; the SSE bridge keeps it fresh (list.*, history.recorded).

function NewListForm({
  onCreate,
  autoFocus = false,
}: {
  onCreate: (kb: string, title: string) => Promise<void>;
  /** Phone: the row opens from the header Plus, so the field takes the caret. Absent on desktop (markup unchanged). */
  autoFocus?: boolean;
}) {
  const [title, setTitle] = useState("");
  const [kb, setKb] = useState<string>("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  // The kb selector offers the corpora that hold documents, and only renders
  // when there is more than one; a single one is picked automatically.
  const { data: allKbs } = useKbs();
  const documentKb = useDocumentKb();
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
        {...(autoFocus ? { autoFocus: true } : {})}
      />
      {kbs.length > 1 && (
        <select
          className="kb-lists__new-kb"
          value={effectiveKb}
          onChange={(e) => setKb(e.target.value)}
          aria-label="kb for the new list"
        >
          {kbs.map((k) => (
            <option key={k.name} value={k.name}>
              {k.name}
            </option>
          ))}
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

function Section({
  title,
  lists,
  onPin,
  onArchive,
}: {
  title: string;
  lists: ListSummary[];
  onPin: (l: ListSummary, pinned: boolean) => void;
  onArchive: (l: ListSummary, archived: boolean) => void;
}) {
  if (lists.length === 0) return null;
  return (
    <section className="kb-lists__section">
      {title && <h2 className="kb-lists__section-title">{title}</h2>}
      <div className="kb-lists__grid">
        {lists.map((l) => (
          <ListCard
            key={`${l.kb}/${l.id}`}
            list={l}
            onPin={onPin}
            onArchive={onArchive}
          />
        ))}
      </div>
    </section>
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

  return (
    <div className="kb-page kb-lists" data-testid="lists-view">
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
          <NewListForm
            onCreate={async (kb, title) => {
              await create(kb, title);
            }}
          />
        )}
      </header>
      {isMobile && newOpen && (
        <NewListForm
          autoFocus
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
      {loading && <LoadingRows rows={3} rowHeight="98px" label="Loading reading lists" />}
      {!loading && !error && pinned.length + active.length + archived.length === 0 && (
        <StateCard
          kind="empty"
          icon={<Icon.Tasks />}
          title="No reading lists yet"
          reason={`A list keeps documents in the order you want to read them, and knows which ones you have read. Make one ${isMobile ? "with the plus above" : "above"}, or from the CLI.`}
          cli={'kb list create "Title"'}
        />
      )}
      <Section title="Pinned" lists={pinned} onPin={onPin} onArchive={onArchive} />
      <Section
        title={pinned.length > 0 ? "Lists" : ""}
        lists={active}
        onPin={onPin}
        onArchive={onArchive}
      />
      {archived.length > 0 && (
        <details className="kb-lists__archived">
          <summary className="kb-lists__section-title">
            Archived ({archived.length})
          </summary>
          <div className="kb-lists__grid">
            {archived.map((l) => (
              <ListCard
                key={`${l.kb}/${l.id}`}
                list={l}
                onPin={onPin}
                onArchive={onArchive}
              />
            ))}
          </div>
        </details>
      )}
    </div>
  );
}
