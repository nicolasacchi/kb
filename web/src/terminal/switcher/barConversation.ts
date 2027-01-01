// The title bar's Conversation control, for the list of terminals that hangs from that bar (`JumpList.tsx`): the list
// offers the same action, by the same door. Null where the bar has none, and for a list outside a title bar.

import { createContext } from "react";
import type { BarAct } from "../TermHeader";

export const BarConversationContext = createContext<Pick<BarAct, "onClick" | "pressed" | "disabled"> | null>(null);
