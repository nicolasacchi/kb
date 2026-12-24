// TAILSPA - which turn (if any) is still being written. Provided by ConvView, read by the row so the
// turn wears an "in progress" mark and its copy button is disabled; null (the default) is today's view.

import { createContext } from "react";

export const ConvProvisionalContext = createContext<string | null>(null);

/** True inside the message being written (`ConvWriting`): a figure is not drawn from half of its source. */
export const ConvGrowingContext = createContext(false);
