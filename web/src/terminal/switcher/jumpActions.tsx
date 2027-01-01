// KEYJUMP: the short group of actions under the terminals of the open list. Six and no more. Each goes through the
// door that exists (the launcher, the title bar's Conversation and Panels controls, the size of the left column, the
// pause with its questions, the "?" sheet), and one that cannot be done now is not there.

import { useContext, type ReactElement } from "react";
import { useLocation, useNavigate } from "react-router-dom";
import { Icon } from "@kb/ui/icons";
import { useSingleKeys } from "../../lib/singleKeys";
import { focusTerminalPane } from "../commands/palette/sendEntry";
import { sizeLabel, useColumnSize } from "../hub/columnSize";
import { buildHubUrl, parseHubUrl } from "../hub/termHub";
import { usePageFullscreen } from "../pageFullscreen";
import { pauseCopy } from "../pause/pauseCopy";
import { canPauseNow } from "../pause/pauseModel";
import { usePauseActions } from "../pause/usePause";
import { useTermRail } from "../rail/context";
import { BarConversationContext } from "./barConversation";
import { sizeKeyText, useJumpChord } from "./jumpChord";
import type { SwitcherRow } from "./switcherModel";

export interface JumpAction {
  id: "new" | "view" | "panel" | "size" | "pause" | "keys";
  label: string;
  icon: ReactElement;
  /** Its own shortcut, when it has one that is on. */
  keys?: string;
  /** The keyboard is back where it was before the list opened. */
  run: () => void;
}

/** What can be done now. `current`: the row of the terminal on screen, when it runs. */
export function useJumpActions(currentId: string | null, current: SwitcherRow | undefined): JumpAction[] {
  const navigate = useNavigate();
  const loc = useLocation();
  const conversation = useContext(BarConversationContext);
  const { railToggle: rail } = useTermRail();
  const fullscreen = usePageFullscreen().on;
  const { pause } = usePauseActions();
  const singleKeys = useSingleKeys();
  const size = useColumnSize();
  const sizeKey = sizeKeyText(useJumpChord());

  const out: JumpAction[] = [
    {
      id: "new",
      label: "New session",
      icon: <Icon.Plus aria-hidden="true" />,
      run: () =>
        void navigate(
          // The Terminals page keeps its filters.
          currentId === null ? buildHubUrl({ launch: true, filter: parseHubUrl(loc.pathname, loc.search).filter }) : buildHubUrl({ launch: true, from: currentId }),
        ),
    },
  ];
  if (conversation !== null && conversation.disabled !== true)
    out.push({
      id: "view",
      label: conversation.pressed === true ? "Show terminal" : "Show conversation",
      icon: conversation.pressed === true ? <Icon.Terminal aria-hidden="true" /> : <Icon.Comment aria-hidden="true" />,
      run: conversation.onClick,
    });
  // The panels are not on screen in full screen, nor under a conversation that fills the window.
  if (rail !== undefined && !fullscreen && document.querySelector('[data-kb-reader="full"]') === null)
    out.push({
      id: "panel",
      label: rail.open ? "Hide right panel" : "Show right panel",
      icon: <Icon.Panel aria-hidden="true" />,
      run: () => {
        // A panel that goes does not take the keyboard with it.
        if (rail.open && document.getElementById(rail.controlsId)?.contains(document.activeElement)) focusTerminalPane();
        rail.toggle();
      },
    });
  if (size !== null && !fullscreen && document.querySelector('[data-kb-reader="full"]') === null)
    out.push({
      id: "size",
      label: sizeLabel(size.next),
      icon: <Icon.PanelLeft aria-hidden="true" />,
      ...(sizeKey === null ? {} : { keys: sizeKey }),
      run: size.go,
    });
  if (current !== undefined && canPauseNow(current.hub.term))
    out.push({
      id: "pause",
      label: pauseCopy.pauseMenu,
      icon: <Icon.Pause aria-hidden="true" />,
      run: () => void pause(current.hub.term, current.hub.live ?? undefined),
    });
  out.push({
    id: "keys",
    label: "All keys",
    icon: <Icon.Keyboard aria-hidden="true" />,
    ...(singleKeys ? { keys: "?" } : {}),
    run: () => void window.dispatchEvent(new CustomEvent("kb:keyhelp.toggle")),
  });
  return out;
}
