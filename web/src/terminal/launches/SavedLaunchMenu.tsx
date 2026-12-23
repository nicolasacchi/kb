// The saved launches beside the hub's New session button (desktop; on a phone
// that button opens the launch sheet, which has them on top). Renders nothing
// while there are none. Choosing one starts it as the dialog would; what the
// dialog would say when it cannot is a toast here.

import { useEffect, useRef, type ReactElement } from "react";
import { Icon } from "@kb/ui/icons";
import { Menu, type MenuItem } from "@kb/ui/Menu";
import { launchHarnessLabel } from "../../lib/termLaunch";
import { toast } from "../../lib/toast";
import { byTouch } from "../focusIntent";
import { useAtCap } from "../hub/TermLimitNote";
import type { TermLaunch } from "./launchesApi";
import { launchRefusal, savedIssue, savedTarget, startTerminal } from "./startTerminal";
import { useTermLaunches } from "./useLaunches";
import "./launches.css";

export function SavedLaunchMenu({
  onLaunched,
}: {
  onLaunched: (id: string, harness: string) => void;
}): ReactElement | null {
  const { items } = useTermLaunches();
  const { atCap } = useAtCap();
  const inflight = useRef<AbortController | null>(null);
  const touch = useRef(false);
  // An operator who left the page is not taken to the terminal.
  useEffect(() => () => inflight.current?.abort(), []);

  const launch = (l: TermLaunch): void => {
    if (inflight.current !== null) return;
    const issue = savedIssue(l);
    if (issue !== null) {
      toast.err(issue);
      return;
    }
    const ctl = new AbortController();
    inflight.current = ctl;
    startTerminal(savedTarget(l), l.prompt ?? "", { from: document.activeElement, touch: touch.current }, ctl.signal).then(
      (id) => {
        inflight.current = null;
        if (id !== null) onLaunched(id, l.harness);
      },
      (e: unknown) => {
        inflight.current = null;
        if (!ctl.signal.aborted) toast.err(launchRefusal(e));
      },
    );
  };

  if (items.length === 0) return null;
  const entries: MenuItem[] = [
    { heading: atCap ? "No room: end a terminal to start another" : "Start a saved launch" },
    ...items.map((l) => ({
      id: l.id,
      label: `${l.name} (${launchHarnessLabel(l.harness)})`,
      disabled: atCap,
      onSelect: () => launch(l),
    })),
  ];
  return (
    <span
      className="kb-savedmenu"
      onClickCapture={(e) => {
        touch.current = byTouch(e);
      }}
    >
      <Menu
        items={entries}
        align="end"
        className="kb-savedmenu__surface"
        surfaceLabel="Saved launches"
        trigger={{
          label: "Saved launches",
          icon: <Icon.ChevDown aria-hidden="true" />,
          testId: "hub-saved",
          className: "kb-savedmenu__btn",
        }}
      />
    </span>
  );
}
