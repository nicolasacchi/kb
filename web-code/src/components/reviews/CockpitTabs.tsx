// PRR-U2 (kb v0.39 "The PR Room," §2 S2) extends this tab strip with
// "report" — present ONLY when the review has an authored report (the
// same "absent → tab doesn't render" pattern `mapAvailable`/`orderAvailable`
// already establish for Map/Reading-order).
//
// ── PRR-U56 (§2 S4 — Timeline tab, design doc §11's SHOULD tier) ──
// Timeline gets the SAME `*Available` gate (`useReviewTimeline`'s 404→null
// degrade, same convention as Map/Order) rather than being unconditional —
// an older server without `GET .../timeline` hides the tab with no stub
// chrome, consistent with every other optional cockpit surface here.
//
// ── V73-K2b (kbc-review/1, design D9) — the Document tab ──
// Same `*Available` gate again (`useReviewDoc`'s 404→null degrade): a review
// with no composed document, or a daemon that predates the surface, hides the
// tab rather than showing empty chrome. It sits LAST so no existing tab's
// position or `data-kbc-review-view` hook moves.
import type { ReactNode } from "react";
import { useIsMobile } from "../../hooks/useIsMobile";
import { Icon } from "../iconSet";
import { TAB_WORDS, tabShowsWord } from "./reviewPhone";

export type CockpitView = "report" | "files" | "map" | "order" | "timeline" | "doc";

export interface CockpitTabsProps {
  compareMode: boolean;
  reportAvailable: boolean;
  mapAvailable: boolean;
  orderAvailable: boolean;
  timelineAvailable: boolean;
  docAvailable: boolean;
  cockpitView: CockpitView;
  onSelect: (view: CockpitView) => void;
}

export default function CockpitTabs({
  compareMode,
  reportAvailable,
  mapAvailable,
  orderAvailable,
  timelineAvailable,
  docAvailable,
  cockpitView,
  onSelect,
}: CockpitTabsProps) {
  const isMobile = useIsMobile();
  if (
    compareMode ||
    !(reportAvailable || mapAvailable || orderAvailable || timelineAvailable || docAvailable)
  ) {
    return null;
  }
  if (isMobile) {
    // PH2CREVROOM - icon plus a short word, the active tab shows its word; 44 px each; the findings toggle
    // sits at the end of the same row (rendered by ReviewDetail beside this strip).
    const tabs: { view: CockpitView; icon: ReactNode; shown: boolean }[] = [
      { view: "report", icon: <Icon.Doc />, shown: reportAvailable },
      { view: "files", icon: <Icon.File />, shown: true },
      { view: "map", icon: <Icon.Graph />, shown: mapAvailable },
      { view: "order", icon: <Icon.ListOrdered />, shown: orderAvailable },
      { view: "timeline", icon: <Icon.Clock />, shown: timelineAvailable },
      { view: "doc", icon: <Icon.BookOpen />, shown: docAvailable },
    ];
    return (
      <div className="kbc-review__view-tabs kbc-review__view-tabs--phone" role="tablist" data-kbc-review-view-tabs>
        {tabs
          .filter((t) => t.shown)
          .map((t) => {
            const active = cockpitView === t.view;
            return (
              <button
                key={t.view}
                type="button"
                role="tab"
                aria-selected={active}
                aria-label={t.view === "order" ? "Reading order" : TAB_WORDS[t.view]}
                className={"kbc-review__view-tab" + (active ? " kbc-review__view-tab--active" : "")}
                onClick={() => onSelect(t.view)}
                data-kbc-review-view={t.view}
              >
                {t.icon}
                {tabShowsWord(active) && <span className="kbc-review__view-tab-word">{TAB_WORDS[t.view]}</span>}
              </button>
            );
          })}
      </div>
    );
  }
  return (
    <div className="kbc-review__view-tabs" role="tablist" data-kbc-review-view-tabs>
      {reportAvailable && (
        <button
          type="button"
          role="tab"
          aria-selected={cockpitView === "report"}
          className={
            "kbc-review__view-tab" + (cockpitView === "report" ? " kbc-review__view-tab--active" : "")
          }
          onClick={() => onSelect("report")}
          data-kbc-review-view="report"
        >
          Report
        </button>
      )}
      <button
        type="button"
        role="tab"
        aria-selected={cockpitView === "files"}
        className={
          "kbc-review__view-tab" + (cockpitView === "files" ? " kbc-review__view-tab--active" : "")
        }
        onClick={() => onSelect("files")}
        data-kbc-review-view="files"
      >
        Files
      </button>
      {mapAvailable && (
        <button
          type="button"
          role="tab"
          aria-selected={cockpitView === "map"}
          className={
            "kbc-review__view-tab" + (cockpitView === "map" ? " kbc-review__view-tab--active" : "")
          }
          onClick={() => onSelect("map")}
          data-kbc-review-view="map"
        >
          Map
        </button>
      )}
      {orderAvailable && (
        <button
          type="button"
          role="tab"
          aria-selected={cockpitView === "order"}
          className={
            "kbc-review__view-tab" +
            (cockpitView === "order" ? " kbc-review__view-tab--active" : "")
          }
          onClick={() => onSelect("order")}
          data-kbc-review-view="order"
        >
          Reading order
        </button>
      )}
      {timelineAvailable && (
        <button
          type="button"
          role="tab"
          aria-selected={cockpitView === "timeline"}
          className={
            "kbc-review__view-tab" +
            (cockpitView === "timeline" ? " kbc-review__view-tab--active" : "")
          }
          onClick={() => onSelect("timeline")}
          data-kbc-review-view="timeline"
        >
          Timeline
        </button>
      )}
      {docAvailable && (
        <button
          type="button"
          role="tab"
          aria-selected={cockpitView === "doc"}
          className={
            "kbc-review__view-tab" + (cockpitView === "doc" ? " kbc-review__view-tab--active" : "")
          }
          onClick={() => onSelect("doc")}
          data-kbc-review-view="doc"
        >
          Document
        </button>
      )}
    </div>
  );
}
