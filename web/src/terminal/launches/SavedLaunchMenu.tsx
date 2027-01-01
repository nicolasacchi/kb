// The saved launches beside the hub's New session button (desktop; on a phone
// that button opens the launch sheet, which has them on top). Renders nothing
// while there are none. Choosing one starts it as the dialog would; what the
// dialog would say when it cannot is a toast here. While a launch is under way,
// from here or from the dialog, it says so and no entry can be chosen.

import { useEffect, useRef, type ReactElement } from "react";
import { useQueryClient } from "@tanstack/react-query";
import { Icon } from "@kb/ui/icons";
import { Menu, type MenuItem } from "@kb/ui/Menu";
import { launchHarnessLabel } from "../../lib/termLaunch";
import { toast } from "../../lib/toast";
import { byTouch } from "../focusIntent";
import { joinsWindow } from "../groups/windowGroup";
import { useAtCap } from "../hub/TermLimitNote";
import { ignoreHeldPress } from "../pressGuards";
import type { TermLaunch } from "./launchesApi";
import { useSettledClick } from "./rowGuards";
import { launchRefusal, launchUnderWay, savedIssue, savedTarget, startTerminal, useLaunchUnderWay, whileUnderWay } from "./startTerminal";
import { useTermLaunches } from "./useLaunches";
import "./launches.css";

export function SavedLaunchMenu({
  onLaunched,
  joins,
}: {
  /** The named group that the window is about: it starts there. */
  joins?: string;
  onLaunched: (id: string, harness: string) => void;
}): ReactElement | null {
  const { items } = useTermLaunches();
  const qc = useQueryClient();
  const { atCap } = useAtCap();
  const launching = useLaunchUnderWay();
  const counts = useSettledClick(items);
  const inflight = useRef<AbortController | null>(null);
  const touch = useRef(false);
  // An operator who left the page is not taken to the terminal.
  useEffect(() => () => inflight.current?.abort(), []);

  const launch = (l: TermLaunch): void => {
    if (launchUnderWay()) return;
    const issue = savedIssue(l);
    if (issue !== null) {
      toast.err(issue);
      return;
    }
    const ctl = new AbortController();
    inflight.current = ctl;
    const press = { from: document.activeElement, touch: touch.current };
    const start = (group?: string): Promise<string | null> =>
      startTerminal(group === undefined ? savedTarget(l) : { ...savedTarget(l), group }, l.prompt ?? "", press, ctl.signal);
    const started = joins === undefined ? start() : whileUnderWay(ctl.signal, joinsWindow(qc, joins)).then((g) => (ctl.signal.aborted ? null : start(g?.id)));
    started.then(
      (id) => {
        if (id !== null) onLaunched(id, l.harness);
      },
      (e: unknown) => {
        if (!ctl.signal.aborted) toast.err(launchRefusal(e));
      },
    );
  };

  if (items.length === 0) return null;
  const entries: MenuItem[] = [
    { heading: atCap ? "No room: end a terminal to start another" : launching ? "Launching…" : "Start a saved launch" },
    ...items.map((l) => ({
      id: l.id,
      // The folder too: two launches may have the same name.
      label: `${l.name} (${launchHarnessLabel(l.harness)}), ${l.cwd}`,
      disabled: atCap || launching,
      onSelect: () => launch(l),
    })),
  ];
  return (
    <span
      className="kb-savedmenu"
      onKeyDownCapture={ignoreHeldPress}
      onClickCapture={(e) => {
        if (e.target instanceof Element && e.target.closest('[role="menuitem"]') !== null && !counts(e)) {
          // The menu stays open: the next press is a choice.
          e.stopPropagation();
          return;
        }
        touch.current = byTouch(e);
      }}
    >
      {launching && (
        <span role="status" className="kb-savedmenu__status" data-testid="hub-launching">
          Launching…
        </span>
      )}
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
