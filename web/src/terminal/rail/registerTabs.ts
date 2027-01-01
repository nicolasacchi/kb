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
import { KnowledgeRail } from "./knowledge/KnowledgeRail";
import { useKnowledgeMark } from "./knowledge/useSaved";
import { FilesRail } from "../files/FilesRail";
import { useFilesMark } from "../files/useForYou";
import { NowRail } from "./now/NowRail";
import { useNowBadge } from "./now/useNowBadge";
import { useQuestionCount } from "./now/useNowBoard";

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

registerRailTab({ id: "knowledge", label: "Knowledge", useMark: useKnowledgeMark, node: createElement(KnowledgeRail) });

registerRailTab({ id: "files", label: "Files", useMark: useFilesMark, node: createElement(FilesRail) });

registerRailTab({ id: "now", label: "Now", useBadge: useNowBadge, useQuestions: useQuestionCount, node: createElement(NowRail) });
