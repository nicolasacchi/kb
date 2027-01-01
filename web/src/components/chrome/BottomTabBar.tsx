import type { FunctionComponent, ReactNode } from "react";
import { Link, useLocation } from "react-router-dom";
import { Icon } from "@kb/ui/icons";
import { iconFor } from "@kb/ui/iconVerbs";
import { StateMark } from "@kb/ui/StateMark";
import { useNavKb } from "../../hooks/useDocumentKb";
import { useDaemonStatus } from "../../hooks/useDaemonStatus";
import { useInbox } from "../../hooks/useInbox";
import { useNavItems, useNavState } from "../../hooks/useNavState";
import { NAV_ITEMS, needsAttentionText, tabBarItems, type NavId, type TabId } from "../../lib/navItems";
import { useUnseenKilledCount } from "../../terminal/pause/killedSeen";
import { pauseCopy } from "../../terminal/pause/pauseCopy";

// PH2SHELLA - the phone tab bar: Terminals (only for a terminal-admitted
// caller), Worklog, Library, Inbox, More. Search and Capture are icons in the
// Spine (Header.tsx); More opens the NavSheet, which homes every other
// destination, Memory among them. A door's name, glyph, address and
// active routes come from NAV_ITEMS, so the bar cannot differ from the desktop. `tabBarItems` is the pure
// chooser. Badges read caches that already exist (the nav state's blocked
// terminals, the ["inbox"] query NavList reads), never a new fetch. The More
// tab carries a mark ONLY for a degraded daemon or identity
// warnings: attention is per destination, not one merged mark. Mounted only on
// mobile and never on the detail route (see app.tsx).
export default function BottomTabBar({
  onToggleDrawer,
  moreOpen = false,
  warnings = [],
}: {
  onToggleDrawer: () => void;
  moreOpen?: boolean;
  /// Identity/environment-drift warnings (the same list the NavSheet status row shows).
  warnings?: string[];
}) {
  const loc = useLocation();
  const kb = useNavKb();
  const state = useNavState();
  const navItems = useNavItems();
  const { totalOpen } = useInbox();
  const { phase } = useDaemonStatus();
  const blocked = navItems.find((i) => i.id === "terminals")?.badge ?? 0;
  // BPH-S3: the ONLY attention mark of pause-to-free-memory is a terminal the out-of-memory killer stopped
  // (a pause is calm and carries none). It clears once the hub has shown the row.
  const killed = useUnseenKilledCount();
  const p = loc.pathname;
  const degraded = phase === "degraded";
  const moreMark = degraded || warnings.length > 0;

  const tab = (
    id: TabId,
    props: {
      to: string;
      label: string;
      Glyph: FunctionComponent;
      active: boolean;
      aria?: string;
      badge?: ReactNode;
    },
  ) => (
    <Link
      key={id}
      to={props.to}
      className={`kb-tabbar__tab ${props.active ? "is-active" : ""}`}
      aria-label={props.aria ?? props.label}
      aria-current={props.active ? "page" : undefined}
      data-kb-tab={id}
    >
      <props.Glyph aria-hidden />
      {/* The space keeps the word and the count apart for a reader of the text ("Inbox 12", not "Inbox12"). */}
      <span>{props.label}</span> {props.badge}
    </Link>
  );

  const door = (id: NavId & TabId, more: { aria?: string; badge?: ReactNode } = {}) => {
    const item = NAV_ITEMS.find((i) => i.id === id)!;
    return tab(id, { to: item.href({ kb, everything: true }), label: item.label, Glyph: item.Glyph, active: item.isActive(p, state), ...more });
  };

  const ids = tabBarItems(state);
  const InboxGlyph = Icon[iconFor("inbox")];
  const MoreGlyph = Icon[iconFor("more")];

  return (
    <nav className="kb-tabbar" aria-label="primary">
      {ids.map((id) => {
        switch (id) {
          case "library":
          case "worklog":
            return door(id);
          case "terminals":
            return door(id, {
              aria:
                blocked > 0
                  ? `Terminals, ${needsAttentionText(blocked)}`
                  : killed > 0
                    ? pauseCopy.tabBarKilled(killed)
                    : "Terminals",
              badge:
                blocked > 0 ? (
                  <span className="kb-tabbar__badge" data-testid="tabbar-badge-terminals" aria-hidden="true">
                    {blocked}
                  </span>
                ) : killed > 0 ? (
                  <span className="kb-tabbar__badge kb-tabbar__badge--dot" data-testid="tabbar-mark-killed" aria-hidden="true">
                    <StateMark state="needs" />
                  </span>
                ) : null,
            });
          case "inbox":
            return tab(id, {
              to: "/inbox",
              label: "Inbox",
              Glyph: InboxGlyph,
              active: p === "/inbox",
              aria: totalOpen > 0 ? `Inbox, ${totalOpen} open` : "Inbox",
              badge:
                totalOpen > 0 ? (
                  // The number alone, like the Terminals tab: a mark before it leaves no room for two digits.
                  <span className="kb-tabbar__badge" data-testid="tabbar-badge-inbox" aria-hidden="true">
                    {totalOpen > 99 ? "99+" : totalOpen}
                  </span>
                ) : null,
            });
          case "more":
            return (
              <button
                key={id}
                type="button"
                className={`kb-tabbar__tab ${moreOpen ? "is-active" : ""}`}
                aria-label={moreMark ? "More, needs attention" : "More"}
                aria-expanded={moreOpen}
                aria-controls="kb-navsheet"
                data-kb-tab="more"
                onClick={onToggleDrawer}
              >
                <MoreGlyph aria-hidden />
                <span>More</span>
                {moreMark && (
                  <span className="kb-tabbar__badge kb-tabbar__badge--dot" data-testid="tabbar-more-mark" aria-hidden="true">
                    <StateMark state="needs" />
                  </span>
                )}
              </button>
            );
        }
      })}
    </nav>
  );
}
