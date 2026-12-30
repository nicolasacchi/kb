// How a surface inside a terminal's pane opens the pane's "Move to group": a row of the More menus. Null where there
// is nothing to move: a daemon without groups, or no row yet.

import { createContext } from "react";

export const MoveGroupContext = createContext<(() => void) | null>(null);
