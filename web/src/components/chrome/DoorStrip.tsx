import { Link } from "react-router-dom";
import { DoorStrip as UiDoorStrip, type DoorItem } from "@kb/ui/DoorStrip";
import { needsAttentionText, type ResolvedNavItem } from "../../lib/navItems";

// The desktop door strip (Spine switcher slot). Renders an already-resolved
// list, so hidden doors are absent and badges are normalised integers.
// DKSHELLA: the markup is the shared `@kb/ui/DoorStrip`; this file only maps a
// resolved nav item to a door and wears the router Link.
export default function DoorStrip({
  items,
  pathname,
  kb,
}: {
  items: ResolvedNavItem[];
  pathname: string;
  kb: string | null;
}) {
  const states = new Map(items.map((item) => [item.id as string, item.state?.(pathname)]));
  const doors: DoorItem[] = items.map((item) => ({
    id: item.id,
    label: item.label,
    icon: <item.Glyph />,
    href: item.href({ kb }),
    active: item.isActive(pathname),
    badge: item.badge,
    ...(item.testid ? { attrs: { "data-testid": item.testid } } : {}),
  }));
  return (
    <UiDoorStrip
      items={doors}
      ariaLabel="Primary"
      badgeSr={needsAttentionText}
      renderLink={(item, node, linkProps) => (
        <Link to={item.href ?? "/"} state={states.get(item.id)} {...linkProps}>
          {node}
        </Link>
      )}
    />
  );
}
