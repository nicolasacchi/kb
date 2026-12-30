// CONVRAIL — the ONE registration site for rail tabs. A side-effect module:
// it imports only the registry and the tab components, never `@xterm/*` and
// never `TerminalPanel`, so the shell can import it without pulling xterm
// into the main chunk (see no-static-xterm.test.ts). Later rail units append
// their own `registerRailTab` line here.

import { createElement } from "react";
import { registerRailTab } from "./registry";
import { ConversationRail } from "./ConversationRail";
import { AgentsRail } from "./agents/AgentsRail";
import { useAgentsBadge } from "./agents/useAgentsBadge";
import { ChangesRail } from "./changes/ChangesRail";
import { BoardRail } from "./board/BoardRail";
import { useBoardBadge } from "./board/useBoardBadge";
import { KnowledgeRail } from "./knowledge/KnowledgeRail";
import { FilesRail } from "../files/FilesRail";
import { NowRail } from "./now/NowRail";
import { useNowBadge } from "./now/useNowBadge";
import { CommandsRail } from "../commands/palette/CommandsRail";

registerRailTab({
  id: "conversation",
  label: "Conversation",
  badge: undefined,
  node: createElement(ConversationRail),
});

registerRailTab({ id: "agents", label: "Agents", useBadge: useAgentsBadge, badgeKind: "running", node: createElement(AgentsRail) });

registerRailTab({
  id: "changes",
  label: "Changes",
  badge: undefined,
  node: createElement(ChangesRail),
});

registerRailTab({ id: "board", label: "Board", useBadge: useBoardBadge, node: createElement(BoardRail) });

registerRailTab({
  id: "knowledge",
  label: "Knowledge",
  badge: undefined,
  node: createElement(KnowledgeRail),
});

registerRailTab({ id: "files", label: "Files", node: createElement(FilesRail) });

registerRailTab({ id: "now", label: "Now", useBadge: useNowBadge, node: createElement(NowRail) });

registerRailTab({
  id: "commands",
  label: "Commands",
  node: createElement(CommandsRail),
});
