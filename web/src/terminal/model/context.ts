// How a surface inside a terminal's pane opens the pane's "Change model" (ModelDialog): the model in the title bar and
// the More menu. Null where the model cannot be changed with one line, or the terminal is over.

import { createContext } from "react";

export const ModelSwitchContext = createContext<(() => void) | null>(null);
