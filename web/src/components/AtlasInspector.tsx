import { useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import { Link } from "react-router-dom";
import { useQuery } from "@tanstack/react-query";
import {
  ApiError,
  fetchSimilar,
  type SimilarOut,
  type DocSummary,
} from "../api/client";
import { useAnchors } from "../hooks/useAnchors";
import { useInspectorCollapsed } from "../hooks/useInspectorCollapsed";
import { useIsMobile } from "../hooks/useIsMobile";
import { artifactHref } from "../lib/artifactHref";
import { layoutStress, type StressPoint } from "../lib/atlasSelection";
import { relativeAge, tagsFor } from "../lib/derive";
import { sessionTurnUrl } from "../lib/sessionsUrl";
import TagPill from "./TagPill";
import { Icon } from "@kb/ui/icons";
import { LoadingRows } from "@kb/ui/LoadingRows";
import { Sheet, type Detent } from "@kb/ui/Sheet";
import { PanelFold, PanelMini, PanelRows, PanelSection } from "@kb/ui/SidePanel";
import { StateCard } from "@kb/ui/StateCard";

// The details of the dot chosen on the atlas map, in the shared side panel's
// look. Three homes, one content: the column beside the map (computer), a slot
// at the top of the map-home list (`inSlot`), and a bottom sheet on a phone,
// where the map fills the screen and a panel under it would open off screen.

/// One entry per session whose touches set includes the chosen dot. The atlas
/// view derives this from its already-loaded `sessionPolylines`, so the panel
/// makes no extra request.
export type InspectorSessionTouch = {
  sessionId: string;
  color: string;
  preview?: string;
};

// How many embedding-space neighbours to ask for, and the k of the
// layout-stress comparison.
const NEIGHBOR_LIMIT = 8;

/// This dot's row in the operator-vs-machine comparison, as the SERVER
/// computed and ordered it (distance desc, id asc). `null` when the onion skin
/// is off, or when this artifact was never hand-placed.
export type InspectorFieldRow = {
  distance: number;
  rank: number;
  total: number;
};

type Props = {
  kb: string;
  doc: DocSummary | null;
  onClear: () => void;
  touchedBySessions?: InspectorSessionTouch[];
  /// Every dot's 2-D logical coords, for the far-on-the-map count. Passed down
  /// so AtlasView's `points` stays the single source.
  atlasPoints: StressPoint[];
  /// A similar document's card re-centers and selects that dot.
  onSelectNeighbor: (id: string) => void;
  fieldRow?: InspectorFieldRow | null;
  /// Drawn inside another panel: no box, no Shrink, the stored collapsed
  /// choice does not apply, and nothing without a chosen dot.
  inSlot?: boolean;
};

export default function AtlasInspector(props: Props) {
  const { doc, onClear, inSlot = false } = props;
  const mobile = useIsMobile();
  const { collapsed, toggle } = useInspectorCollapsed("atlas");
  const [detent, setDetent] = useState<Detent>("peek");
  const open = doc !== null;
  useEffect(() => {
    if (open) setDetent("peek");
  }, [open]);

  // Shrink and Expand replace each other: the keyboard follows.
  const pressed = useRef(false);
  const shrinkRef = useRef<HTMLButtonElement>(null);
  useEffect(() => {
    if (!pressed.current) return;
    pressed.current = false;
    if (collapsed) document.querySelector<HTMLElement>("#kb-atlas-insp-mini button")?.focus();
    else shrinkRef.current?.focus();
  }, [collapsed]);
  const flip = () => {
    pressed.current = true;
    toggle();
  };

  // Clear takes its own button away: the keyboard goes to Shrink, or to the
  // panel the details were drawn in. (A sheet returns the focus by itself.)
  const cleared = useRef<HTMLElement | null>(null);
  useEffect(() => {
    if (open || !cleared.current) return;
    const panel = cleared.current;
    cleared.current = null;
    (shrinkRef.current ?? panel).focus();
  }, [open]);
  const clear = (from: HTMLElement) => {
    cleared.current = from.closest<HTMLElement>("aside");
    onClear();
  };

  if (inSlot) {
    if (!doc) return null;
    return (
      <div className="kb-atlas-insp kb-atlas-insp--slot">
        <Chosen {...props} doc={doc} onClear={clear} />
      </div>
    );
  }

  if (mobile) {
    if (!doc) return null;
    return (
      <Sheet
        open
        detent={detent}
        onDetentChange={setDetent}
        onClose={onClear}
        title="Chosen document"
        titleHidden
        slim
        peek="55dvh"
        full="92dvh"
      >
        <div className="kb-atlas-insp kb-atlas-insp--sheet">
          <Chosen {...props} doc={doc} onClear={clear} />
        </div>
      </Sheet>
    );
  }

  if (collapsed) {
    return (
      <PanelMini<never>
        id="kb-atlas-insp-mini"
        className="kb-atlas-insp kb-atlas-insp--collapsed"
        label="atlas inspector (collapsed)"
        tabs={[]}
        onOpenTab={() => undefined}
        onExpand={flip}
        expandAttrs={{ "aria-label": "Expand panel", title: "Expand panel", "aria-expanded": "false" }}
      />
    );
  }

  const shrink = (
    <button
      ref={shrinkRef}
      type="button"
      className="kb-panel__btn kb-atlas-insp__icon"
      onClick={flip}
      title="Shrink panel"
      aria-label="Shrink panel"
      aria-expanded="true"
    >
      <Icon.Arrow aria-hidden="true" />
    </button>
  );

  return (
    <aside
      className={doc ? "kb-panel kb-atlas-insp" : "kb-panel kb-atlas-insp kb-atlas-insp--empty"}
      aria-label="atlas inspector"
    >
      <div className="kb-panel__body">
        {doc ? (
          <Chosen {...props} doc={doc} onClear={clear} shrink={shrink} />
        ) : (
          <div className="kb-atlas-insp__in">
            <div className="kb-panel__tools kb-atlas-insp__end">{shrink}</div>
            <StateCard kind="empty" size="inline" title="Click a dot to see its document." />
          </div>
        )}
      </div>
    </aside>
  );
}

function Chosen({
  kb,
  doc,
  onClear,
  touchedBySessions,
  atlasPoints,
  onSelectNeighbor,
  fieldRow,
  shrink,
}: Omit<Props, "doc" | "onClear"> & {
  doc: DocSummary;
  onClear: (from: HTMLElement) => void;
  shrink?: React.ReactNode;
}) {
  const { isAnchored, toggle } = useAnchors();
  const [details, setDetails] = useState(false);
  const tags = tagsFor(doc);
  const age = relativeAge(doc.indexed_at_unix ?? doc.mtime_unix);
  const anchored = isAnchored(kb, doc.id);
  const href = artifactHref(kb, doc.source_relative);
  // A dot past the Library's loaded page comes with its title and place only.
  const known = doc.word_count != null;
  const inside = whatIsInside(doc);

  // Another document starts at the top. When one of the cards below chose it,
  // the card is gone: the keyboard goes to the new title.
  const root = useRef<HTMLDivElement>(null);
  const title = useRef<HTMLHeadingElement>(null);
  const fromCard = useRef<string | null>(null);
  useLayoutEffect(() => {
    const scroller = root.current?.closest(".kb-panel__body, .kb-sheet__body");
    if (scroller) scroller.scrollTop = 0;
    if (fromCard.current === doc.id) title.current?.focus();
    fromCard.current = null;
  }, [doc.id]);

  return (
    <div className="kb-atlas-insp__in" ref={root}>
      <div className="kb-atlas-insp__head">
        <h2 className="kb-atlas-insp__title" tabIndex={-1} ref={title}>
          {doc.title || "(untitled)"}
        </h2>
        {(doc.folder || age) && (
          <p className="kb-panel__meta">{[doc.folder, age].filter(Boolean).join(" · ")}</p>
        )}
        <div className="kb-panel__tools">
          <Link to={href} className="kb-panel__btn kb-panel__btn--main kb-atlas-insp__btn--primary">
            Open
          </Link>
          <a className="kb-panel__btn" href={href} target="_blank" rel="noopener noreferrer">
            Open in a new tab
          </a>
          <button
            type="button"
            className="kb-panel__btn"
            onClick={() => toggle(kb, doc.id)}
            aria-pressed={anchored}
          >
            {anchored ? "Anchored" : "Anchor"}
          </button>
          <span className="kb-atlas-insp__end">
            <button
              type="button"
              className="kb-panel__btn kb-atlas-insp__icon"
              onClick={(e) => onClear(e.currentTarget)}
              title="Clear selection"
              aria-label="Clear selection"
            >
              <Icon.X aria-hidden="true" />
            </button>
            {shrink}
          </span>
        </div>
      </div>

      {doc.summary && <p className="kb-atlas-insp__summary">{doc.summary}</p>}

      {tags.length > 0 && (
        <PanelSection title="Tags">
          <div className="kb-atlas-insp__tags">
            {tags.map((t, i) => (
              <TagPill key={t} tag={t} accent={i === 0} />
            ))}
          </div>
        </PanelSection>
      )}

      <PanelSection title="Similar documents">
        <Similar
          kb={kb}
          docId={doc.id}
          atlasPoints={atlasPoints}
          onSelect={(id) => {
            fromCard.current = id;
            onSelectNeighbor(id);
          }}
        />
      </PanelSection>

      {/* Where YOU put this one, versus where the model did. The number is
          the daemon's (Procrustes-aligned); the panel only reads it. */}
      {fieldRow && (
        <PanelSection title="Your place on the map">
          <p
            className="kb-panel__hint"
            title={`Displacement ${fieldRow.distance.toFixed(3)}. Ranked by the daemon (largest disagreement first, ties by id), after the two fields are fitted into one frame.`}
          >
            #{fieldRow.rank} of {fieldRow.total} documents you placed by hand, counted from the
            one farthest from where the machine put it.
          </p>
        </PanelSection>
      )}

      {touchedBySessions && touchedBySessions.length > 0 && (
        <PanelSection title="Sessions">
          <ul className="kb-panel__list">
            {touchedBySessions.map((s) => (
              <li key={s.sessionId}>
                <Link
                  to={sessionTurnUrl(s.sessionId, null)}
                  className="kb-panel__row kb-atlas-insp__session"
                >
                  <span
                    className="kb-atlas-insp__swatch"
                    style={{ background: s.color }}
                    aria-hidden="true"
                  />
                  <span className="kb-panel__name">{s.preview ?? s.sessionId.slice(0, 12)}</span>
                </Link>
              </li>
            ))}
          </ul>
        </PanelSection>
      )}

      {(known || doc.backlinks != null) && (
        <PanelFold title="Details" open={details} onOpen={setDetails} testId="atlas-details">
          <ul className="kb-atlas-insp__facts">
            {doc.word_count != null && <li>Words: {doc.word_count.toLocaleString()}</li>}
            {doc.backlinks != null && <li>Links here: {doc.backlinks}</li>}
            {known && <li>Inside: {inside.length > 0 ? inside.join(", ") : "text only"}</li>}
          </ul>
        </PanelFold>
      )}
    </div>
  );
}

const counted = (n: number | null | undefined, one: string): string | null =>
  n ? `${n} ${one}${n === 1 ? "" : "s"}` : null;

/// What the document holds besides text, in words.
function whatIsInside(doc: DocSummary): string[] {
  return [
    counted(doc.svg_count, "drawing"),
    counted(doc.code_block_count, "code block"),
    counted(doc.table_count, "table"),
    doc.has_canvas || doc.has_form || doc.has_animation || doc.has_details || doc.has_drag
      ? "interactive parts"
      : null,
    doc.longread ? "a long read" : null,
  ].filter((s): s is string => s !== null);
}

const NOT_READY = "Similar documents are not ready for this kb yet.";

// Embedding-space neighbours, in the server's order. Plain useQuery under
// `["atlasSimilar", kb, id]` (documented in queryClient.ts, not bridged),
// `staleTime: Infinity`.
function Similar({
  kb,
  docId,
  atlasPoints,
  onSelect,
}: {
  kb: string;
  docId: string;
  atlasPoints: StressPoint[];
  onSelect: (id: string) => void;
}) {
  const q = useQuery({
    queryKey: ["atlasSimilar", kb, docId] as const,
    queryFn: ({ signal }) => fetchSimilar(kb, docId, NEIGHBOR_LIMIT, signal),
    staleTime: Infinity,
  });
  const neighbors: SimilarOut[] = q.data?.neighbors ?? [];
  const stress = useMemo(
    () => layoutStress(docId, neighbors.map((n) => n.id), atlasPoints),
    [docId, neighbors, atlasPoints],
  );

  if (q.isPending) return <LoadingRows rows={3} label="Loading similar documents" />;
  if (q.isError && !(q.error instanceof ApiError && q.error.status === 404)) {
    return (
      <StateCard
        kind="degraded"
        size="inline"
        headingLevel={4}
        title="Similar documents could not be loaded."
        actions={[{ label: "Try again", onClick: () => void q.refetch() }]}
      />
    );
  }
  if (neighbors.length === 0) {
    return <StateCard kind="empty" size="inline" headingLevel={4} title={NOT_READY} />;
  }
  return (
    <>
      <PanelRows
        key={docId}
        items={neighbors}
        what="similar documents"
        testId="atlas-similar"
        row={(n) => (
          <li key={n.id}>
            <button
              type="button"
              className="kb-panel__row kb-atlas-insp__neighbor"
              onClick={() => onSelect(n.id)}
              title={`${n.title || n.id}, similarity ${n.cosine.toFixed(3)}`}
            >
              <span className="kb-panel__name">{n.title || n.id}</span>
              <span className="kb-atlas-insp__bar" aria-hidden="true">
                <span
                  className="kb-atlas-insp__fill"
                  style={{ width: `${Math.max(0, Math.min(1, n.cosine)) * 100}%` }}
                />
              </span>
            </button>
          </li>
        )}
      />
      {stress.total > 0 && (
        <p
          className="kb-panel__hint"
          title="A flat map can never keep every distance: some documents that are close in meaning are drawn far apart (see distill.pub on t-SNE and UMAP). That is a property of the projection, not a fault of this one."
        >
          {stress.farCount} of {stress.total} of these are drawn far away on the map.
        </p>
      )}
    </>
  );
}
