// QUOTE - what the Quote button of an answer and of a code block calls. Null (the default) where nothing can be
// quoted from: the row is then what it is without it.

import { createContext } from "react";

export const ConvQuoteContext = createContext<((text: string) => void) | null>(null);
