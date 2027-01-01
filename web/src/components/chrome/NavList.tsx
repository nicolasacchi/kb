import { useState } from "react";
import { Link, useLocation } from "react-router-dom";
import { Icon } from "@kb/ui/icons";
import { iconFor } from "@kb/ui/iconVerbs";
import { IconBtn, iconBtnClass } from "@kb/ui/IconBtn";
import { StateMark, type StateMarkState } from "@kb/ui/StateMark";
import { matchActiveNavItem, needsAttentionText, withKb } from "../../lib/navItems";
import { useNavItems } from "../../hooks/useNavState";
import { useNavKb } from "../../hooks/useDocumentKb";
import { useAnchors } from "../../hooks/useAnchors";
import { useInbox } from "../../hooks/useInbox";
import { useSlatesAttention } from "../../hooks/useSlates";
import { useIdentity } from "../../hooks/useArtifactHost";
import { questionsText } from "../../terminal/hub/boards";
import { useLiveSessions } from "../../hooks/useLiveSessions";
import { useSnoozedRows } from "../../hooks/useSnoozedRows";
import { useDesk } from "../../hooks/useDesk";
import { useDaemonStatus } from "../../hooks/useDaemonStatus";
import { GuestsNavRow } from "../guests/GuestsDoors";
import { blockedCount, waitingCount } from "../../lib/liveSessionLanes";
import { artifactHref } from "../../lib/artifactHref";
import { cycleTheme, loadPrefs } from "../../api/prefs";
import type { AggregatedStatus, Phase } from "../../api/sse";
import { PHASE_LABEL } from "../DaemonDetail";
import type { NavPanel } from "./NavPanels";

// Destination list shown inside the phone's NavSheet (the More tab). Reuses the
// shared NAV_ITEMS so it never drifts from the desktop header's doors, and is
// the phone's one home for everything the Spine's right slot hides at <=860px
// (PH2SHELLA): the Waiting row (with its count) leads the sheet, then the
// doors, Inbox and Anchors, the Desk row (only when it has a count), Saved
// queries, the Icon guide and the daemon status row; identity is a caption,
// Settings and the theme are header icons. Badge counts read the same
// TanStack cache entries the header pills do (["inbox"]/["anchors"], invariant
// #23, no new fetch). `onNavigate` closes the sheet after a destination pick; a
// panel row (saved queries, icon guide, status) calls `onOpenPanel` instead and
// the app swaps this sheet for that panel.

const THEME_ICON = { dark: "themeDark", light: "themeLight", system: "themeAuto" } as const;

/// The status row's one-line summary: warnings first, then the same ladder the
/// old floating pill used (errors, in-flight, open comments, fleet size, phase).
export function statusSummary(status: AggregatedStatus, warnings: readonly string[]): string {
  if (warnings.length > 0) {
    return `${warnings.length} environment warning${warnings.length === 1 ? "" : "s"}`;
  }
  if (status.openErrors > 0) return `${status.openErrors} open error${status.openErrors === 1 ? "" : "s"}`;
  if (status.inFlight > 0) return `${status.inFlight} in flight`;
  if (status.openComments > 0) return `${status.openComments} open comment${status.openComments === 1 ? "" : "s"}`;
  if (status.daemons.length > 1) return `${status.daemons.length} daemons`;
  return PHASE_LABEL[status.phase];
}

const PHASE_MARK: Record<Phase, StateMarkState> = {
  idle: "idle",
  indexing: "working",
  degraded: "needs",
  disconnected: "ended",
};

export default function NavList({
  onNavigate,
  onOpenPanel = () => {},
  warnings = [],
}: {
  onNavigate: () => void;
  onOpenPanel?: (p: NavPanel) => void;
  /// Identity/environment-drift warnings (verifyAgainstIdentity), shown in the status row.
  warnings?: string[];
}) {
  const loc = useLocation();
  const kb = useNavKb();
  const navItems = useNavItems();
  const onInbox = loc.pathname === "/inbox";
  const onAnchors = loc.pathname === "/anchors";
  const onSettings = loc.pathname === "/settings";
  const { totalOpen } = useInbox();
  const { count: anchorCount } = useAnchors();
  // The questions addressed to the operator on every open slate
  // (lib/slateLanes.questionsForYou, off `ask_for_you` on GET /api/slates).
  // Hidden at zero by the render guard below, which is what stops the chip
  // flashing a `0` between mount and the first response: the hook returns 0
  // while loading and 0 when nothing waits, and `> 0` treats both the same.
  const slateAttention = useSlatesAttention();
  // On the door that leads to the boards, whichever that is for this caller.
  const boardsDoor = matchActiveNavItem("/slates", navItems)?.id;
  const identity = useIdentity();
  const { attentionRows } = useSnoozedRows(useLiveSessions().rows);
  const waiting = waitingCount(attentionRows);
  const blocked = blockedCount(attentionRows);
  const status = useDaemonStatus();
  const [theme, setTheme] = useState<keyof typeof THEME_ICON>(() => loadPrefs().theme);
  const ThemeGlyph = Icon[iconFor(THEME_ICON[theme])];
  const SavedGlyph = Icon[iconFor("savedQueries")];
  const GuideGlyph = Icon[iconFor("info")];

  return (
    <nav className="kb-navlist" aria-label="views">
      <div className="kb-navlist__head">
        <span className="kb-navlist__title">kb</span>
        <Link
          to="/settings"
          className={iconBtnClass({ look: true, className: "kb-navlist__hbtn" })}
          aria-label="Settings"
          title="Settings"
          aria-current={onSettings ? "page" : undefined}
          data-testid="navlist-settings"
          onClick={onNavigate}
        >
          <Icon.Settings aria-hidden />
        </Link>
        <IconBtn
          className="kb-ibtn kb-navlist__hbtn"
          label="cycle theme"
          titleText={`theme: ${theme}, tap to cycle`}
          testId="navlist-theme"
          icon={<ThemeGlyph aria-hidden />}
          onClick={() => setTheme(cycleTheme())}
        />
      </div>
      {identity?.user && (
        <div className="kb-navlist__caption" data-testid="navlist-identity">
          {`Signed in as ${identity.user}`}
        </div>
      )}
      {/* ELSEWHERE: with terminals this number stands on the Terminals row below, once. */}
      {identity?.terminal_admitted !== true && (blocked > 0 || waiting > 0) && (
        <Link
          to="/sessions#running-elsewhere"
          className="kb-navlist__row kb-navlist__row--waiting"
          data-testid="navlist-waiting"
          onClick={onNavigate}
        >
          <span className="kb-navlist__glyph" aria-hidden="true">
            <Icon.Terminal />
          </span>
          <span className="kb-navlist__label">
            {blocked > 0 ? "Blocked on you" : "Waiting on you"}
            {blocked > 0 && waiting > 0 && (
              <span className="kb-navlist__sub" data-testid="navlist-waiting-sub">{` · ${waiting} waiting`}</span>
            )}
          </span>
          <span className="kb-navlist__badge kb-navlist__badge--door">
            {blocked > 0 ? blocked : waiting}
          </span>
        </Link>
      )}
      {navItems.map((item) => {
        const active = item.isActive(loc.pathname);
        return (
          <Link
            key={item.id}
            to={item.href({ kb, everything: true })}
            className={`kb-navlist__row ${active ? "is-active" : ""}`}
            aria-current={active ? "page" : undefined}
            onClick={onNavigate}
          >
            <span className="kb-navlist__glyph" aria-hidden="true">
              <item.Glyph />
            </span>
            <span className="kb-navlist__label">{item.label}</span>
            {item.badge > 0 && (
              <>
                <span className="kb-navlist__sr">{`, ${needsAttentionText(item.badge)}`}</span>
                <span
                  className="kb-navlist__badge kb-navlist__badge--door"
                  data-testid={`navlist-badge-${item.id}`}
                  aria-hidden="true"
                >
                  {item.badge}
                </span>
              </>
            )}
            {item.id === boardsDoor && slateAttention > 0 && (
              <>
                <span className="kb-navlist__sr">{`, ${questionsText(slateAttention)}`}</span>
                <span
                  className="kb-navlist__badge kb-navlist__badge--slate"
                  data-testid="navlist-badge-slates"
                  aria-hidden="true"
                >
                  {slateAttention}
                </span>
              </>
            )}
          </Link>
        );
      })}
      {/* W3 — homes for the pills the compact header hides. Always present
          (a nav destination shouldn't vanish at count 0); the badge mirrors
          the pill's hide-at-zero semantics. Inbox is fleet-wide (no kb, like
          the header pill); Anchors carries the active space like AnchorPill. */}
      <Link
        to="/inbox"
        className={`kb-navlist__row ${onInbox ? "is-active" : ""}`}
        aria-current={onInbox ? "page" : undefined}
        data-testid="drawer-inbox"
        onClick={onNavigate}
      >
        <span className="kb-navlist__glyph" aria-hidden="true">
          <Icon.Comment />
        </span>
        <span className="kb-navlist__label">Inbox</span>
        {totalOpen > 0 && (
          <span className="kb-navlist__badge kb-navlist__badge--inbox">
            {totalOpen}
          </span>
        )}
      </Link>
      <Link
        to={withKb("/anchors", kb)}
        className={`kb-navlist__row ${onAnchors ? "is-active" : ""}`}
        aria-current={onAnchors ? "page" : undefined}
        data-testid="drawer-anchors"
        onClick={onNavigate}
      >
        <span className="kb-navlist__glyph" aria-hidden="true">
          <Icon.Anchor />
        </span>
        <span className="kb-navlist__label">Anchors</span>
        {anchorCount > 0 && (
          <span className="kb-navlist__badge kb-navlist__badge--anchor">
            {anchorCount}
          </span>
        )}
      </Link>
      <DeskRows onNavigate={onNavigate} />
      {/* GSPA1 - the Guests board row; renders only when /api/identity says [guest] is on. */}
      <GuestsNavRow onNavigate={onNavigate} />
      <button
        type="button"
        className="kb-navlist__row kb-navlist__row--btn"
        data-testid="navlist-saved"
        onClick={() => onOpenPanel("saved")}
      >
        <span className="kb-navlist__glyph" aria-hidden="true">
          <SavedGlyph />
        </span>
        <span className="kb-navlist__label">Saved queries</span>
      </button>
      <button
        type="button"
        className="kb-navlist__row kb-navlist__row--btn"
        data-testid="navlist-guide"
        onClick={() => onOpenPanel("guide")}
      >
        <span className="kb-navlist__glyph" aria-hidden="true">
          <GuideGlyph />
        </span>
        <span className="kb-navlist__label">Icon guide</span>
      </button>
      <button
        type="button"
        className="kb-navlist__row kb-navlist__row--btn kb-navlist__row--status"
        data-testid="navlist-status"
        aria-label={`Daemon status: ${PHASE_LABEL[status.phase]}, ${statusSummary(status, warnings)}`}
        onClick={() => onOpenPanel("status")}
      >
        <span className="kb-navlist__glyph" aria-hidden="true">
          <StateMark state={warnings.length > 0 ? "needs" : PHASE_MARK[status.phase]} />
        </span>
        <span className="kb-navlist__label">{statusSummary(status, warnings)}</span>
      </button>
    </nav>
  );
}

// The Desk (kb desk v2) pill's phone home: one row, present ONLY when the desk
// has a count (the pill is hidden at zero, loading and error), expanding in
// place into its items. A row navigates via artifactHref, like the pill's own.
function DeskRows({ onNavigate }: { onNavigate: () => void }) {
  const { items, attention, loading, error } = useDesk();
  const [open, setOpen] = useState(false);
  if (loading || error || attention === 0) return null;
  const DeskGlyph = Icon.Doc;
  return (
    <>
      <button
        type="button"
        className="kb-navlist__row kb-navlist__row--btn"
        data-testid="navlist-desk"
        aria-expanded={open}
        aria-label={`Desk, ${attention} needing attention`}
        onClick={() => setOpen((o) => !o)}
      >
        <span className="kb-navlist__glyph" aria-hidden="true">
          <DeskGlyph />
        </span>
        <span className="kb-navlist__label">Desk</span>
        <span className="kb-navlist__badge kb-navlist__badge--door" aria-hidden="true">
          {attention}
        </span>
      </button>
      {open &&
        items.map((item) => (
          <Link
            key={`${item.kb}:${item.id}`}
            to={artifactHref(item.kb, item.source_relative)}
            className="kb-navlist__row kb-navlist__row--sub"
            data-testid={`navlist-desk-row-${item.id}`}
            onClick={onNavigate}
          >
            <span className="kb-navlist__label">{item.title || item.source_relative}</span>
          </Link>
        ))}
    </>
  );
}
