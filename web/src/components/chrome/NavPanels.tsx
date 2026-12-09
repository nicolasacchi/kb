import { useState, type ReactNode } from "react";
import { createPortal } from "react-dom";
import { useNavigate } from "react-router-dom";
import { Icon } from "@kb/ui/icons";
import { iconFor } from "@kb/ui/iconVerbs";
import { iconGuide, type GuideEntry } from "@kb/ui/iconGuide";
import { IconBtn } from "@kb/ui/IconBtn";
import { InlineNameField } from "@kb/ui/InlineNameField";
import { Sheet, type Detent } from "@kb/ui/Sheet";
import { useSavedQueries } from "../../hooks/useSavedQueries";
import { ICON_GUIDE } from "../../terminal/phone/iconGuide";
import DaemonDetail from "../DaemonDetail";

// PH2SHELLA - the three panels a NavSheet row opens. Each is a slim Sheet that
// REPLACES the NavSheet (app.tsx closes one before opening the other), sized to
// its content. They carry no routing of their own beyond a saved query's own
// navigate, so they stay renderable in isolation.

/// The panels the phone NavSheet hands over to. Each one REPLACES the sheet
/// (modal sheets are mutually exclusive); app.tsx holds the single value.
export type NavPanel = "saved" | "guide" | "status";

/// A content-sized slim sheet. The detent is local: every open starts at peek.
export function SlimSheet({
  title,
  id,
  onClose,
  children,
}: {
  title: string;
  id: string;
  onClose: () => void;
  children: ReactNode;
}) {
  const [detent, setDetent] = useState<Detent>("peek");
  // Portaled to body: a caller inside the sticky Spine (a stacking context at
  // z-bar) would otherwise cap the sheet and its scrim below the tab bar.
  return createPortal(
    <Sheet open detent={detent} onDetentChange={setDetent} onClose={onClose} title={title} id={id} slim peek="fit" full="92vh">
      {children}
    </Sheet>,
    document.body,
  );
}

/// The guide the shared registry derives, then the terminal panel's own entries
/// appended web-side. An entry whose icon name is not in the icon set is skipped.
export function guideEntries(): GuideEntry[] {
  const out: GuideEntry[] = iconGuide();
  for (const e of ICON_GUIDE) {
    if (e.icon in Icon) out.push({ icon: e.icon as GuideEntry["icon"], name: e.name, what: e.what });
  }
  return out;
}

export function IconGuidePanel({ onClose }: { onClose: () => void }) {
  const entries = guideEntries();
  return (
    <SlimSheet title="Icon guide" id="kb-icon-guide" onClose={onClose}>
      <ul className="kb-guide" aria-label="icon guide">
        {entries.map((e, i) => {
          const G = Icon[e.icon];
          return (
            <li key={`${e.icon}-${i}`} className="kb-guide__row">
              <span className="kb-guide__glyph" aria-hidden="true">
                <G />
              </span>
              <span className="kb-guide__name">{e.name}</span>
              <span className="kb-guide__what">{e.what}</span>
            </li>
          );
        })}
      </ul>
    </SlimSheet>
  );
}

export function SavedQueriesPanel({ onClose }: { onClose: () => void }) {
  const { queries, save, remove } = useSavedQueries();
  const navigate = useNavigate();
  const [naming, setNaming] = useState(false);
  const Dismiss = Icon[iconFor("dismiss")];
  return (
    <SlimSheet title="Saved queries" id="kb-saved-queries" onClose={onClose}>
      {queries.length === 0 ? (
        <div className="kb-saved-pop__empty">none yet</div>
      ) : (
        <ul className="kb-saved-pop__list" aria-label="saved queries">
          {queries.map((q) => (
            <li key={q.name} className="kb-saved-pop__row">
              <button
                type="button"
                className="kb-saved-pop__open"
                onClick={() => {
                  navigate(q.path + q.search);
                  onClose();
                }}
              >
                {q.name}
              </button>
              <IconBtn
                label={`remove ${q.name}`}
                icon={<Dismiss aria-hidden />}
                className="kb-ibtn kb-saved-pop__x"
                onClick={() => remove(q.name)}
              />
            </li>
          ))}
        </ul>
      )}
      {naming ? (
        <InlineNameField
          label="Name this query"
          placeholder="Name this query"
          onConfirm={(name) => {
            if (save(name)) onClose();
            else setNaming(false);
          }}
          onCancel={() => setNaming(false)}
        />
      ) : (
        <button type="button" className="kb-saved-pop__add" data-testid="saved-save-current" onClick={() => setNaming(true)}>
          + save current query
        </button>
      )}
    </SlimSheet>
  );
}

export function StatusPanel({ warnings, onClose }: { warnings: string[]; onClose: () => void }) {
  return (
    <SlimSheet title="Daemon status" id="kb-status-sheet" onClose={onClose}>
      <div className="kb-statuspanel" aria-label="daemon detail">
        {warnings.length > 0 && (
          <div className="pill-panel__warnings" role="alert">
            <div className="pill-panel__warnings-head">environment drift</div>
            {warnings.map((w, i) => (
              <p key={i} className="pill-panel__warning">
                {w}
              </p>
            ))}
          </div>
        )}
        <DaemonDetail />
      </div>
    </SlimSheet>
  );
}

/// The one place the app maps a `NavPanel` value to its sheet.
export function NavPanelHost({
  panel,
  warnings,
  onClose,
}: {
  panel: NavPanel | null;
  warnings: string[];
  onClose: () => void;
}) {
  if (panel === "saved") return <SavedQueriesPanel onClose={onClose} />;
  if (panel === "guide") return <IconGuidePanel onClose={onClose} />;
  if (panel === "status") return <StatusPanel warnings={warnings} onClose={onClose} />;
  return null;
}
