// A project's picture, and the menu at the head of its rows where the operator chooses another one.

import { useMemo, type CSSProperties, type ReactElement } from "react";
import { Menu, type MenuEntry } from "@kb/ui/Menu";
import { ICON_NAMES, PROJECT_ICONS, chooseIcon, projectHue, type KnownIcons, type ProjectIconName } from "./projectIcons";
import "../order/order.css";

export function ProjectIcon({ icon }: { icon: ProjectIconName }): ReactElement {
  return (
    <svg
      className="kb-projicon"
      data-icon={icon}
      viewBox="0 0 24 24"
      fill="none"
      stroke="currentColor"
      strokeWidth="2.2"
      strokeLinecap="round"
      strokeLinejoin="round"
      aria-hidden="true"
      focusable="false"
    >
      <path d={PROJECT_ICONS[icon]} />
    </svg>
  );
}

const capital = (s: string): string => s.charAt(0).toUpperCase() + s.slice(1);

/** `icons`: the pictures of every project of the list. */
export function ProjectIconMenu({ project, icons }: { project: string; icons: KnownIcons }): ReactElement | null {
  const mine = icons.get(project)?.icon;
  const items = useMemo<MenuEntry[]>(() => {
    const hue = projectHue(project);
    return ICON_NAMES.map((icon) => {
      const other = [...icons].find(([p, c]) => p !== project && c.icon === icon && projectHue(p) === hue)?.[0];
      return {
        id: icon,
        label: capital(icon),
        icon: <ProjectIcon icon={icon} />,
        onSelect: () => chooseIcon(project, icon),
        // The same picture in the same colour would say it is one project.
        ...(other === undefined ? {} : { disabled: true, reason: `${other} has it` }),
      };
    });
  }, [project, icons]);
  if (mine === undefined) return null;
  const name = `Picture of ${project}`;
  return (
    <span className="kb-order__menu kb-order__menu--small kb-hubsw__picture" style={{ "--hubsw-hue": projectHue(project) } as CSSProperties}>
      <Menu
        fixed
        align="start"
        items={items}
        surfaceLabel={name}
        trigger={(ctx) => (
          <button ref={ctx.ref} id={ctx.triggerId} type="button" className="kb-hubact__btn" data-testid="project-icon" aria-label={name} title={`${name}: choose another`} {...ctx.aria} onClick={ctx.toggle}>
            <ProjectIcon icon={mine} />
          </button>
        )}
      />
    </span>
  );
}
