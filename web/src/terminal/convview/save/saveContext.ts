// "Save to kb" on an answer: what a row of the turn list calls. Null (the default) where an answer is not offered
// for saving, such as a subagent's own turns under its card; the row is then exactly what it is without it.

import { createContext } from "react";
import type { Turn } from "../../../api/generated/Turn";

export const ConvSaveContext = createContext<((turn: Turn) => void) | null>(null);
