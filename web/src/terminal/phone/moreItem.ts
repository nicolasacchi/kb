// PHUI-TERM - the shape of a row a host adds to the phone More sheet (the `menuItems` prop of the panel).

import type { Icon } from "@kb/ui/icons";

export type MoreIconName = keyof typeof Icon;

export interface MoreItem {
  id: string;
  label: string;
  icon: MoreIconName;
  onSelect: () => void;
  /** A destructive row (warn colour). */
  tone?: "warn";
  /** A switch with this state: flipping it leaves the sheet open. Absent: an action. */
  checked?: boolean;
}
