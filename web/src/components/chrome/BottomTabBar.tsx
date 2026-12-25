import type { FunctionComponent, ReactNode, SVGProps } from "react";
import { Link, useLocation } from "react-router-dom";
import { Icon } from "@kb/ui/icons";
import { iconFor } from "@kb/ui/iconVerbs";
import { StateMark } from "@kb/ui/StateMark";
import { useExplicitKb } from "../../hooks/useActiveKb";
import { useDaemonStatus } from "../../hooks/useDaemonStatus";
import { useInbox } from "../../hooks/useInbox";
import { useNavItems, useNavState } from "../../hooks/useNavState";
import { tabBarItems, underPath, withKb, type TabId } from "../../lib/navItems";
import { useUnseenKilledCount } from "../../terminal/pause/killedSeen";
import { pauseCopy } from "../../terminal/pause/pauseCopy";

// PH2SHELLA - the phone tab bar: Library, Sessions, Terminals (Memory for a
// caller who is not terminal-admitted, so there are always five), Inbox, More.
// Search and Capture left the bar for the Spine (Header.tsx); More opens the
// NavSheet, which homes every other destination. `tabBarItems` is the pure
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
  const kb = useExplicitKb();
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
      Glyph: FunctionComponent<SVGProps<SVGSVGElement>>;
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

  const ids = tabBarItems(state);
  const InboxGlyph = Icon[iconFor("inbox")];
  const MoreGlyph = Icon[iconFor("more")];

  return (
    <nav className="kb-tabbar" aria-label="primary">
      {ids.map((id) => {
        switch (id) {
          case "library":
            return tab(id, { to: withKb("/", kb), label: "Library", Glyph: Icon.Grid, active: p === "/" });
          case "worklog":
            return tab(id, {
              to: withKb("/sessions", kb),
              label: "Sessions",
              Glyph: Icon.Terminal,
              active: underPath(p, "/sessions") || underPath(p, "/slates") || underPath(p, "/replay"),
            });
          case "terminals":
            return tab(id, {
              to: "/terminals",
              label: "Terminals",
              Glyph: Icon.TerminalHub,
              active: underPath(p, "/terminals") || underPath(p, "/term"),
              aria:
                blocked > 0
                  ? `Terminals, ${blocked} need attention`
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
          case "memory":
            return tab(id, { to: withKb("/memory", kb), label: "Memory", Glyph: Icon.Brain, active: p === "/memory" });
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
