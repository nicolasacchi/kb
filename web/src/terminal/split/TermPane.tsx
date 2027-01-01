// One terminal of the terminal page: its panel with everything the page gives it (the first prompt of a
// launch, End, Restart, the Commands button, the switcher). The page mounts one of these per pane; a pane
// knows nothing of the other one.

import { Suspense, lazy, useCallback, useMemo, useRef, useState, type ReactElement } from "react";
import { useQueryClient } from "@tanstack/react-query";
import { IconBtn } from "@kb/ui/IconBtn";
import { StateCard } from "@kb/ui/StateCard";
import { Icon } from "@kb/ui/icons";
import type { LiveStatusRow } from "../../api/generated/LiveStatusRow";
import { LIVE_SESSIONS_KEY } from "../../hooks/useLiveSessions";
import { usePhonePanel } from "../../hooks/useIsMobile";
import { useEndTerm } from "../../components/TermControls";
import { unsavedLoss } from "../../lib/unsaved";
import type { TermRow } from "../../api/terms";
import { AgentLargePage } from "../agents/AgentLargePage";
import { BindingChip } from "../BindingChip";
import { CommandsButton } from "../commands/palette/CommandsButton";
import { useOpenView } from "../convfirst/useOpenView";
import { pressOf } from "../focusIntent";
import { rowActions } from "../hub/hubActions";
import { joinHub } from "../hub/termHub";
import { MoveGroupContext } from "../groups/context";
import { MOVE_LABEL, MoveToGroup, moveRowProps } from "../groups/MoveToGroup";
import { useGroups } from "../groups/useGroups";
import { ModelSwitchContext } from "../model/context";
import { ModelDialog } from "../model/ModelDialog";
import { canSwitch } from "../model/models";
import { useHubRowActions } from "../hub/useHubActions";
import { useTermPrefs } from "../hub/useTermPrefs";
import { setOpenAs, useOpenAs } from "../openAs";
import type { MoreItem } from "../phone/moreItem";
import { TermRestartContext, type TermRestartContextValue } from "../TermRestartContext";
import TermSwitcher from "../switcher/TermSwitcher";
import type { TermBinding } from "../binding";
import { termPanelCode } from "../termCode";
import { useTermTitle } from "../useTermTitle";
import { EndedCard } from "../pause/EndedCard";
import { useFullscreen } from "../useFullscreen";
import { WaysHost } from "../ways/WaysHost";
import { useIsOnlyPane } from "./paneContext";
import { useFirstPrompt } from "./useFirstPrompt";

const TerminalPanel = lazy(termPanelCode.forLazy);

/** TIDY2: a row stand-in while only a launch hint exists (Restart is then not offered). */
function placeholderRow(id: string, harness: string): TermRow {
  return {
    id,
    harness,
    cwd: null,
    started_unix: null,
    resume_sid: null,
    pane_pid: null,
    cols: null,
    rows: null,
    bracket_paste_flag: false,
    pane_dead: false,
    exit_code: null,
    grid_owner: null,
    conf_version: 0,
    anchor_pid: null,
    stale: false,
  };
}

/** The way out of full screen over what has no title bar of its own: the card of a terminal that ended, and the loading one. */
function ExitFullscreen(): ReactElement | null {
  const phonePanel = usePhonePanel();
  const phone = useIsOnlyPane() && phonePanel;
  const fs = useFullscreen(null, phone);
  if (!fs.on) return null;
  return (
    <IconBtn
      label="Exit full screen"
      icon={<Icon.Collapse aria-hidden="true" />}
      testId="kb-pane-exit-fullscreen"
      className="kb-split__exitfull"
      keys={fs.keys}
      onClick={fs.exit}
    />
  );
}

/** "Move to group" of the terminal that is open, called as its title bar calls it. */
function MoveTerminal({ row, title, onClose }: { row: TermRow; title: string; onClose: () => void }): ReactElement {
  const prefs = useTermPrefs();
  const props = useMemo(() => moveRowProps(joinHub([row], [], prefs)[0]!), [row, prefs]);
  return <MoveToGroup {...props} title={title} onClose={onClose} />;
}

const NOOP = (): void => {};
const ASSUME_ENDED = { assumeEnded: true } as const;

/**
 * TIDY2: provides the ended card's Restart: the hub row's own restart path (resume the
 * same session in the same cwd, carry the label/pin, kill the old row). Always rendered
 * at the same tree position (so the panel never remounts when the row appears); with no
 * row it provides nothing and the card offers no Restart. The context value keeps its
 * identity until the row, the prefs or the launch state change, so the panel subtree is
 * not handed a new object on every render of the route.
 */
function TermRestartHost({
  row,
  termId,
  harness,
  children,
}: {
  row: TermRow | undefined;
  termId: string;
  harness: string;
  children: ReactElement;
}): ReactElement {
  const prefs = useTermPrefs();
  const hubRow = useMemo(() => joinHub([row ?? placeholderRow(termId, harness)], [], prefs)[0]!, [row, termId, harness, prefs]);
  const { restart, busy } = useHubRowActions(hubRow, NOOP, ASSUME_ENDED);
  const hasRow = row !== undefined;
  const value = useMemo((): TermRestartContextValue | null => {
    if (!hasRow) return null;
    const plan = rowActions({ ...hubRow, term: { ...hubRow.term, pane_dead: true } }).restart;
    // Without a session, a tool or a folder it leads to the launcher, which asks.
    return { run: (e) => void restart(pressOf(e)), busy, why: plan.ok || plan.door !== null ? null : plan.why };
  }, [hasRow, hubRow, restart, busy]);
  return <TermRestartContext.Provider value={value}>{children}</TermRestartContext.Provider>;
}

export interface TermPaneProps {
  termId: string;
  harness: string;
  /** The terminal's row; absent while only its launch is known. */
  row: TermRow | undefined;
  binding: TermBinding;
  /** This terminal was launched from this window just now. */
  fitOnOpen: boolean;
  /** The panel asked to go (`byFinger`: with a touch; `back`: by the phone's Back). Whether its terminal stays open is the panel's to say (`TerminalPanelProps.onClose`). */
  onClose: (byFinger?: boolean, back?: boolean) => void;
  /** After an End: the list is read again. */
  onEnded: () => void;
  /** Desktop, two terminals on the page: they trade places. */
  onSwapSides?: () => void;
  /** BPH-S3: after the ended card's Remove (absent: the list is read again, as after an End). */
  onRemoved?: () => void;
}

export function TermPane({
  termId,
  harness,
  row,
  binding,
  fitOnOpen,
  onClose,
  onEnded,
  onSwapSides,
  onRemoved,
}: TermPaneProps): ReactElement {
  const phonePanel = usePhonePanel();
  const alone = useIsOnlyPane();
  // The terminal, or its conversation alone. A first prompt is typed into the terminal, so it is there then.
  const open = useOpenView({ termId, row, launched: fitOnOpen });
  const openRef = useRef(open);
  openRef.current = open;
  // HUBPROMPT: the launch dialog's first prompt, consumed once; a reload or a second visit gets none.
  const first = useFirstPrompt(termId, row, () => {
    if (openRef.current.view !== "terminal") openRef.current.showTerminal();
  });
  // "Open beside" of the More menu: the switcher's list opens and asks which one. Counted, so each press asks.
  const [asked, setAsked] = useState(0);
  // DK-TERM-A: End is a row of the panel's own menu (the phone's is the More sheet's last row): it asks this
  // host through `onRequestEnd`, which keeps the one confirm and the one kill (#30).
  const endCtl = useEndTerm(onEnded);
  const qc = useQueryClient();
  // Read when it is pressed: the pane does not follow the live rows for it.
  const lossNow = (): string | null =>
    unsavedLoss(qc.getQueryData<LiveStatusRow[]>(LIVE_SESSIONS_KEY)?.find((r) => r.term === termId)?.status?.save);
  const named = useTermTitle(termId);
  const name = named !== null && named.source !== "fallback" ? named.title : undefined;
  const ended = row?.pane_dead === true;
  const chip = binding.presumed ? <BindingChip /> : null;
  const openAs = useOpenAs();
  const [choosing, setChoosing] = useState(false);
  const chooseModel = useCallback(() => setChoosing(true), []);
  const changeModel = canSwitch(harness) && !ended && row?.stale !== true ? chooseModel : null;
  // Where it stands in the lists. The switcher and the menus of the page read the groups from here too.
  const { known: hasGroups } = useGroups();
  const [moving, setMoving] = useState(false);
  const openMove = useCallback(() => setMoving(true), []);
  const moveGroup = hasGroups && row !== undefined ? openMove : null;
  if (row?.ended !== undefined) {
    // BPH-S3: a terminal that is not running (paused, killed, exited) shows its card in the pane's place:
    // what happened, why, and one tap to resume. The rail beside it keeps the Conversation readable.
    return (
      <>
        <ExitFullscreen />
        <EndedCard
          term={row}
          name={named?.title ?? harness}
          sessionId={binding.presumed ? null : (binding.sid ?? null)}
          onRemoved={onRemoved ?? onEnded}
        />
        {/* No title bar here: the list of terminals opens by its key. */}
        <TermSwitcher currentId={termId} keyOnly sheet={phonePanel && alone} />
      </>
    );
  }
  const loading = (
    <>
      <ExitFullscreen />
      <StateCard kind="loading" title="Loading terminal" reason={harness} />
    </>
  );
  /** What both views are given. */
  const shared = {
    termId,
    sid: binding.sid ?? "",
    harness,
    onClose,
    headerActions: (
      <>
        {chip}
        {phonePanel ? null : <CommandsButton termId={termId} harness={harness} />}
        <TermSwitcher currentId={termId} iconOnly askBeside={asked} />
      </>
    ),
    switcher: <TermSwitcher currentId={termId} iconOnly sheet />,
    binding: chip ?? undefined,
    onRequestEnd: endCtl.available
      ? () => void endCtl.end({ termId, name, harness, cwd: row?.cwd, stale: row?.stale === true, ended, loss: lossNow() })
      : undefined,
    endRemove: ended || row?.stale === true,
    endPending: endCtl.pending,
    onOpenBeside: () => setAsked((n) => n + 1),
    onSwapSides,
  };
  const openAsItem: MoreItem = {
    id: "open-as",
    label: "Open agents as a conversation",
    icon: "Comment",
    checked: openAs === "conversation",
    onSelect: () => setOpenAs(openAs === "conversation" ? "terminal" : "conversation"),
  };
  const only: MoreItem = { id: "conversation-only", label: "Conversation without the terminal", icon: "Comment", onSelect: open.showConversation };
  const opens = !open.offered ? [] : open.view === "terminal" && !open.first ? [only, openAsItem] : [openAsItem];
  const modelItem: MoreItem = { id: "model", label: "Change model", icon: "Swap", onSelect: chooseModel };
  const moveItem: MoreItem = { id: "move-group", label: MOVE_LABEL, icon: "Group", onSelect: openMove };
  const viewItems = phonePanel ? [...opens, ...(changeModel ? [modelItem] : []), ...(moveGroup ? [moveItem] : [])] : undefined;

  // Only "terminal" mounts the terminal: its panel is what connects.
  let view = loading;
  const { Panel } = open;
  if (open.view === "terminal") {
    view = (
      <TerminalPanel
        {...shared}
        initialInput={first.text}
        waitingInput={first.waiting ?? undefined}
        fitOnOpen={fitOnOpen}
        viewItems={viewItems}
        conversation={open.offered ? { show: open.showConversation, first: open.first } : undefined}
      />
    );
  } else if (open.view === "conversation" && Panel !== null && row !== undefined) {
    view = <Panel {...shared} row={row} viewItems={viewItems} onTerminal={open.showTerminal} />;
  }
  return (
    <Suspense fallback={loading}>
      <TermRestartHost row={row} termId={termId} harness={harness}>
        <ModelSwitchContext.Provider value={changeModel}>
          <MoveGroupContext.Provider value={moveGroup}>
            <WaysHost termId={termId} harness={harness} row={row} sid={binding.sid} presumed={binding.presumed} {...(name ? { name } : {})}>
              {view}
            </WaysHost>
          </MoveGroupContext.Provider>
          {phonePanel && alone ? <AgentLargePage termId={termId} /> : null}
          {choosing && changeModel ? (
            <ModelDialog
              termId={termId}
              harness={harness}
              onClose={() => setChoosing(false)}
              showTerminal={open.view === "terminal" ? undefined : open.showTerminal}
            />
          ) : null}
          {moving && moveGroup && row !== undefined ? (
            <MoveTerminal row={row} title={named?.title ?? harness} onClose={() => setMoving(false)} />
          ) : null}
        </ModelSwitchContext.Provider>
      </TermRestartHost>
    </Suspense>
  );
}
