import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { Link } from "react-router-dom";
import { PanelSection } from "@kb/ui/SidePanel";
import { StateCard } from "@kb/ui/StateCard";
import type { AtlasEdge, DocSummary } from "../api/client";
import type { AtlasPointsResponse } from "../hooks/useAtlasPoints";
import AtlasView, { WorkingSetBar } from "./AtlasView";
import { artifactHref } from "../lib/artifactHref";
import { censusBump } from "../lib/census";
import { galleryUrl } from "../lib/galleryUrl";

// W3.M-d — the map-home shell: the atlas as a navigation surface, with a
// list projection of whatever is selected on it.
//
// THE GATE (read this before making it easier to reach). Map-home is an
// EVIDENCE-GATED promotion: the local-only atlas census (lib/census.ts)
// decides whether the map ever replaces the grid as the flagship home, and
// that census holds almost nothing yet — so the gate CANNOT have fired.
// Therefore this shell is reachable ONLY by an explicit `?shell=map` URL or
// by the Settings → Preferences "home" toggle an operator flips deliberately
// (`Prefs.home`, default `"grid"`). NAV_ITEMS is deliberately untouched: a
// prominent map entry point would manufacture the very evidence the census
// exists to measure. The numeric flip criterion is recorded in
// `api/prefs.ts` beside the `Home` type.
//
// Zero new fetches: the map's rows arrive from AtlasView itself
// (`onRowsChange` — the full-corpus `/atlas/points` merge the map is already
// drawing, else the gallery's loaded page), and the panel renders the
// selection out of those rows in hand. The pivot to a real gallery list goes
// through the SHIPPED `ids=` atom via `galleryUrl` (invariant #35 — no new
// filter atom), capped like every other atlas id pivot.
//
// The panel is the ONE column beside the map: the chosen dot's details
// (AtlasView draws them into a slot here) above the chosen set.
//
// Desktop only — the caller gates on `useIsMobile()`. A full-viewport map on
// a phone reads as a workbench, fights the ≤860px `.atlas` overrides, and
// contradicts the v0.23 one-button-one-sheet reader contract.

/// How many selected rows the panel renders before it says "and N more".
/// The panel is a ~340px column, not a virtualized grid; the gallery pivot
/// is the honest destination for a big selection.
const MAX_PANEL_ROWS = 200;

export default function MapShell({
  kb,
  docs,
  edges,
  points,
  docsTotal,
  onRecomputeDone,
}: {
  kb: string;
  /// The gallery's loaded page — AtlasView's fallback row source and its
  /// rich-field lookup table. Passed straight through.
  docs: DocSummary[];
  edges?: AtlasEdge[];
  points?: AtlasPointsResponse;
  docsTotal?: number;
  onRecomputeDone?: () => void;
}) {
  // The shell owns the lasso working set (AtlasView takes it as a
  // controlled prop) so the map and its list projection can never disagree.
  const [selection, setSelection] = useState<Set<string>>(() => new Set());
  // The rows the map is actually drawing, handed up by AtlasView.
  const [rows, setRows] = useState<DocSummary[]>(docs);
  const onRowsChange = useCallback((next: DocSummary[]) => setRows(next), []);

  // Census: one "opened" per mount of the shell (a deliberate `?shell=map`
  // entry), and one "selection made" per transition from empty → non-empty.
  // Density counters only — no streak, no goal, nothing rendered back at the
  // operator except the raw Settings table.
  useEffect(() => {
    censusBump("home.map.open");
  }, []);
  const hadSelection = useRef(false);
  useEffect(() => {
    const has = selection.size > 0;
    if (has && !hadSelection.current) censusBump("home.map.select");
    hadSelection.current = has;
  }, [selection]);

  // A kb switch invalidates every id in the working set (AtlasView clears its
  // own copy on `[kb]`; the controlled owner must do the same or the shell
  // would keep projecting kb A's ids over kb B's map).
  useEffect(() => {
    setSelection(new Set());
  }, [kb]);

  const [slot, setSlot] = useState<HTMLDivElement | null>(null);

  const selectedRows = useMemo(
    () => rows.filter((d) => selection.has(d.id)),
    [rows, selection],
  );

  return (
    <div className="map-shell" data-map-shell-selected={selection.size}>
      <div className="map-shell__map">
        <AtlasView
          docs={docs}
          kb={kb}
          edges={edges}
          points={points}
          docsTotal={docsTotal}
          onRecomputeDone={onRecomputeDone}
          shell
          selection={selection}
          onSelectionChange={setSelection}
          onRowsChange={onRowsChange}
          inspectorHost={slot}
        />
      </div>
      <aside
        className="kb-panel map-shell__panel"
        aria-label="map selection"
        tabIndex={-1}
        data-testid="map-shell-panel"
      >
        <div className="kb-panel__body map-shell__body">
          <div className="map-shell__slot" ref={setSlot} />
          {selection.size === 0 ? (
            // Hidden by CSS while the slot above holds a chosen dot.
            <div className="map-shell__none">
              <StateCard
                kind="empty"
                size="inline"
                title="Nothing chosen yet."
                reason="Turn on lasso in the map's bar and draw around some documents."
                actions={[{ label: "Go to the list", href: galleryUrl(kb) }]}
                renderLink={(href, children) => <Link to={href}>{children}</Link>}
              />
            </div>
          ) : (
            <>
              <PanelSection
                title="Chosen documents"
                note={`${selection.size.toLocaleString()} of ${rows.length.toLocaleString()}`}
              >
                <ol className="kb-panel__list map-shell__rows">
                  {selectedRows.slice(0, MAX_PANEL_ROWS).map((d) => (
                    <li key={d.id}>
                      <Link
                        className="kb-panel__row map-shell__row-link"
                        to={artifactHref(kb, d.source_relative ?? d.path)}
                        title={d.source_relative ?? d.path}
                      >
                        <span className="kb-panel__name">{d.title || d.id}</span>
                        {d.folder ? <span className="kb-panel__meta">{d.folder}</span> : null}
                      </Link>
                    </li>
                  ))}
                </ol>
                {selectedRows.length > MAX_PANEL_ROWS && (
                  <p className="kb-panel__hint">
                    and {(selectedRows.length - MAX_PANEL_ROWS).toLocaleString()} more. Open the
                    selection as a list to page through them.
                  </p>
                )}
                {/* Honesty: a lasso can enclose ids the panel has no row for
                    (a stale id). Say so rather than quietly showing fewer. */}
                {selectedRows.length < selection.size && (
                  <p className="kb-panel__hint">
                    {(selection.size - selectedRows.length).toLocaleString()} selected dot
                    {selection.size - selectedRows.length === 1 ? "" : "s"} aren't in the loaded
                    row set and aren't listed here
                  </p>
                )}
              </PanelSection>
              {/* The working-set verbs are the SAME component the atlas view
                  docks under its canvas, hosted here so the shell never grows
                  a second home for them, including the map→gallery pivot
                  through `galleryUrl`'s `ids=` atom (#35, capped there).
                  `onPivot` only adds this shell's own counter. */}
              <WorkingSetBar
                kb={kb}
                selection={selection}
                docs={rows}
                onClear={() => setSelection(new Set())}
                onPivot={() => censusBump("home.map.pivot")}
              />
            </>
          )}
        </div>
      </aside>
    </div>
  );
}
