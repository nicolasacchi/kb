// An agent's terminal shown as its conversation alone: the Conversation view over the whole pane, what the agent
// asks and the composer under it. There is no terminal behind it: no engine, no ticket, no connection, and the
// pool does not count it. The agent goes on in tmux; what is sent goes over the REST routes the phone's composer
// uses, in the terminal's one input line (`inputLine.ts`).
//
// Everything here is a part another surface has already: the title bars, the view, the phone's composer and its
// Commands sheet, the answers of the Terminals page (`answer/`). What the connection says elsewhere comes from the
// list and the live status; what neither says is not shown. What needs the screen says "Show terminal"
// (`useOpenView.ts` owns that switch).
//
// A chunk of its own. It must not import the engine or `@xterm/*` (`no-static-xterm.test.ts`).

import { useCallback, useContext, useEffect, useLayoutEffect, useMemo, useRef, useState, type MouseEvent, type ReactElement } from "react";
import { createPortal } from "react-dom";
import { Link } from "react-router-dom";
import { Icon } from "@kb/ui/icons";
import { IconBtn } from "@kb/ui/IconBtn";
import type { MenuItem } from "@kb/ui/Menu";
import { Sheet, type Detent } from "@kb/ui/Sheet";
import { QueryClientContext } from "@tanstack/react-query";
import type { TermRow } from "../../api/terms";
import { useConfirm } from "../../components/ConfirmProvider";
import { cwdBase } from "../../components/TermControls";
import { useBoardPermission, useDispatchHolds } from "../../hooks/useDispatch";
import { usePhonePanel } from "../../hooks/useIsMobile";
import { useLiveSessions } from "../../hooks/useLiveSessions";
import { toast } from "../../lib/toast";
import { AgentLarge } from "../agents/AgentLarge";
import { AttachStatus, DropHint } from "../attach/AttachStatus";
import { useFileDrop } from "../attach/useFileDrop";
import { TermAnswer } from "../answer/TermAnswer";
import { askingOf } from "../answer/answerModel";
import { setHideBar, useHideBar } from "../barHide";
import { focusBack, focusFirstControl, isLeaveKey, phonePanelFocus } from "../barFocus";
import { composeHere } from "../composeHere";
import { closeOpenTerminal } from "../enginePool";
import { byTouch, useFocusIntent } from "../focusIntent";
import { phoneFullscreenAvailable } from "../fullscreen";
import { chipText, trustedOwner } from "../gridOwner";
import { agentName } from "../harnessCaps";
import { KeepsColours } from "../KeepsColours";
import { SwitchedWay } from "../SwitchedWay";
import { GoOnHere } from "../restart/GoOnHere";
import { WaysMenuContext } from "../ways/context";
import { WayStartLine } from "../ways/WayStartLine";
import { useSwitchRows } from "../hub/useSwitchRows";
import type { HubRow } from "../hub/termHub";
import { withLimitChip } from "../limits/limitsModel";
import { useLimitChip } from "../limits/useUsageLimits";
import { chooseKind } from "../liveLook";
import { useLooking } from "../looked";
import { MoveGroupContext } from "../groups/context";
import { ModelSwitchContext } from "../model/context";
import { ATTACH_VERB, CLOSE_VERB, END_VERB, FROM_EARLIER_VERB, HIDE_BAR_VERB, MODEL_VERB, MOVE_GROUP_VERB, SPLIT_GROUP, TO_EARLIER_VERB, VERBS_GROUP, VIEW_GROUP, WHOLE_FULLSCREEN_OFF, WHOLE_FULLSCREEN_VERB, coloursLabel, endLabel, type MoreVerb } from "../moreVerbs";
import { UNSURE_WORDS, askFacts, rowAsks, surelyAsks } from "../needs/askFacts";
import { asksPermission } from "../needs/needsYou";
import { asksNow, foundAnswered, liveRowOf } from "../needs/stillAsking";
import { useCoveredNeeds } from "../needs/useCoveredNeeds";
import { setOpenAs, useOpenAs } from "../openAs";
import { coloursItem, useTerminalLook } from "../useTerminalLook";
import { useTermRail } from "../rail/context";
import { useIsOnlyPane } from "../split/paneContext";
import { statusChips } from "../statusChips";
import type { TerminalPanelProps } from "../TerminalPanel.lazy";
import { TermHeader, type BarAct } from "../TermHeader";
import { useTermRestart } from "../TermRestartContext";
import { exitText } from "../TermStateOverlay";
import { useTermFont } from "../termFont";
import { FULLSCREEN_FAILED, useFullscreen, useToggleOrSay, useToggleWholeOrSay } from "../useFullscreen";
import { useTouchGuard } from "../useScrollPin";
import { CommandSheet } from "../phone/CommandSheet";
import { Composer, type ComposerHandle } from "../phone/Composer";
import { sendKey, type Drive } from "../phone/driveApi";
import { terminalOwnsEscape } from "../phone/escape";
import { readFont } from "../phone/fontSteps";
import { MoreActionsContext, createMoreActions, useRegisterMoreAction } from "../phone/moreActions";
import type { MoreItem } from "../phone/moreItem";
import { MoreSheet, restoreFocusAfterMore } from "../phone/MoreSheet";
import { leaveInPrompt, openedWith, sendFailed } from "../phone/openWith";
import { LISTED, LISTED_WORD } from "../phone/PhoneTitleBar";
import { useSheetHistory } from "../phone/useSheetHistory";
import { useVisualHeight } from "../phone/useVisualHeight";
import { tellQuotePlace } from "../quote/quotePlace";
import { useHoldUntilDone } from "../prompts/whenDone";
import { WhenDoneBar } from "../prompts/WhenDoneBar";
import "../phone/phone.css";
import "../phone/drive.css";
import { ConvRunContext, convRunState, useConvRunHost } from "../convview/ConvRun";
import { ConvView, type ConvViewHandle } from "../convview/ConvView";
import "../terminal.css";
import "./convPanel.css";

/** A second Stop is another Esc, which can mean something else to the agent: not before this. */
export const STOP_AGAIN_MS = 3_000;
/** A file dropped while there is no composer to take it. */
export const DROP_NOT_TAKEN = "The file was not taken: nothing can be sent to this terminal now.";

export interface ConvPanelProps
  extends Pick<
    TerminalPanelProps,
    "termId" | "sid" | "harness" | "onClose" | "headerActions" | "switcher" | "binding" | "onRequestEnd" | "endRemove" | "endPending" | "onOpenBeside" | "onSwapSides"
  > {
  row: TermRow;
  /** Phone: the More sheet's rows about how agents open. */
  viewItems?: readonly MoreItem[];
  /** Show the terminal, which connects then. `why` is said to the reader. */
  onTerminal: (why?: string) => void;
}

const NOTHING = (): void => undefined;

/** The height of `box` in whole px; null before it is laid out. */
function useBoxHeight(box: HTMLElement | null): number | null {
  const [height, setHeight] = useState<number | null>(null);
  useLayoutEffect(() => {
    if (!box) return;
    const read = (): void => setHeight(box.clientHeight);
    read();
    if (typeof ResizeObserver === "undefined") return;
    const ro = new ResizeObserver(read);
    ro.observe(box);
    return () => ro.disconnect();
  }, [box]);
  return height;
}

/** What the agent asks, answered here (`answer/useAnswer.ts`), or where it can be answered. */
function Ask({ row, harness, onTerminal }: { row: HubRow; harness: string; onTerminal: () => void }): ReactElement {
  const asking = askingOf(row);
  const held = useDispatchHolds(asking?.live.session_id ?? "");
  // Answered right here, on the card.
  const onCard = useBoardPermission(asking !== null && asksPermission(asking.live) ? asking.live : null) !== null;
  const unsure = row.live !== null && askFacts(row.live).unsure;
  return (
    <div className="kb-convpanel__ask" data-testid="convpanel-ask">
      <TermAnswer row={row} place="panel" />
      {asking === null ? (
        <p className="kb-convpanel__note">{unsure ? `${UNSURE_WORDS}.` : `${agentName(harness)} is waiting for you.`}</p>
      ) : null}
      {asking !== null && held === true && !onCard ? (
        <p className="kb-convpanel__note" data-testid="convpanel-dispatch">
          This question waits on the <Link to="/dispatch">Dispatch page</Link>.
        </p>
      ) : null}
      <button type="button" className="kb-convpanel__btn" data-testid="convpanel-ask-terminal" onClick={onTerminal}>
        Show terminal
      </button>
    </div>
  );
}

interface StopProps {
  drive: Drive;
  off: boolean;
  title: string;
  /** Only an open question keeps it off: whether that still stands, read again at the press. */
  recheck: (() => boolean | Promise<boolean>) | null;
}

function StopButton({ drive, off, title, recheck }: StopProps): ReactElement {
  const [sent, setSent] = useState(false);
  const checking = useRef(false);
  useEffect(() => {
    if (!sent) return;
    const timer = window.setTimeout(() => setSent(false), STOP_AGAIN_MS);
    return () => window.clearTimeout(timer);
  }, [sent]);
  const press = async (): Promise<void> => {
    if (sent || checking.current || (off && recheck === null)) return;
    if (off && recheck !== null) {
      // Esc answers an open question with no, so it goes only when there is none.
      checking.current = true;
      try {
        if (await recheck()) return;
      } finally {
        checking.current = false;
      }
    }
    setSent(true);
    sendKey(drive, "Esc").catch((e: unknown) => {
      setSent(false);
      sendFailed(e);
    });
  };
  return (
    <button
      type="button"
      className="kb-convpanel__btn"
      data-testid="convpanel-stop"
      // Not `disabled`: the button that was pressed keeps the keyboard.
      aria-disabled={off || sent}
      title={sent ? "Stop was sent" : title}
      onClick={() => void press()}
    >
      <Icon.Stop aria-hidden="true" />
      Stop
    </button>
  );
}

/** Phone: the Commands sheet over the dock, opened by its button and by the More sheet's row. */
function CommandsOpener({ drive }: { drive: Drive }): ReactElement {
  const [open, setOpen] = useState(false);
  useRegisterMoreAction("commands", () => setOpen(true));
  return (
    <>
      {open ? <CommandSheet drive={drive} onClose={() => setOpen(false)} /> : null}
      <button type="button" className="kb-convpanel__btn" data-testid="convpanel-commands" aria-haspopup="dialog" aria-expanded={open} onClick={() => setOpen(!open)}>
        <Icon.Commands aria-hidden="true" />
        Commands
      </button>
    </>
  );
}

/** The program has ended, or its holder does not answer: nothing can be sent. */
function Over({ row, onTerminal }: { row: TermRow; onTerminal: () => void }): ReactElement {
  const restart = useTermRestart();
  return (
    <div className="kb-convpanel__over" data-testid="convpanel-over">
      <p className="kb-convpanel__note" role="status">
        {row.pane_dead ? `Session ended, ${exitText(row.exit_code)}.` : "The terminal does not answer now."}
      </p>
      {row.pane_dead && restart !== null ? (
        <button
          type="button"
          className="kb-convpanel__btn"
          data-testid="convpanel-restart"
          disabled={restart.busy || restart.why !== null}
          title={restart.why ?? undefined}
          onClick={restart.run}
        >
          Restart
        </button>
      ) : null}
      <button type="button" className="kb-convpanel__btn" data-testid="convpanel-show-terminal" onClick={onTerminal}>
        <Icon.Terminal aria-hidden="true" />
        Show terminal
      </button>
    </div>
  );
}

export function ConvPanel(props: ConvPanelProps): ReactElement {
  const { termId, harness, row } = props;
  const phonePanel = usePhonePanel();
  const phone = useIsOnlyPane() && phonePanel;
  const rail = useTermRail();
  const { openPanels } = rail;
  const confirm = useConfirm();
  const { rows: liveRows } = useLiveSessions();
  const hubRow = useSwitchRows().find((r) => r.term.id === termId);
  const live = liveRows.find((r) => r.term === termId);
  // A binding that is lost while the conversation is read does not end it: it keeps the session it reads.
  const bound = rail.presumed ? undefined : rail.sid || undefined;
  const lastSid = useRef(props.sid);
  if (bound !== undefined) lastSid.current = bound;
  const sid = lastSid.current;

  const alive = !row.pane_dead && !row.stale;
  const blocked = alive && live?.blocked === true;
  // A question that surely stands. One that may have been answered keeps nothing off.
  const asks = blocked && surelyAsks(live) && !foundAnswered(live, termId);
  const running = live?.state === "working" || live?.state === "stalled";
  const working = alive && live?.state === "working";
  const status = liveRows.find((r) => r.session_id === sid)?.status;
  const limit = useLimitChip(harness, status?.provider);
  const chips = useMemo(() => withLimitChip(statusChips(status), limit), [status, limit]);
  const pct = status?.context_pct;
  const contextPct = typeof pct === "number" && Number.isFinite(pct) && pct >= 0 && pct <= 100 ? pct : null;
  const grid = row.cols !== null && row.rows !== null && row.cols > 0 && row.rows > 0 ? { cols: row.cols, rows: row.rows } : null;
  const phase = row.pane_dead ? "ended" : LISTED;
  const project = row.cwd ? cwdBase(row.cwd) : undefined;

  useLooking(termId, bound, false);
  // The notice of the page is out of sight here: what is asked stands under the conversation, and is said by this.
  const [announce, setAnnounce] = useState("");
  useCoveredNeeds(true, liveRows, setAnnounce);

  const drive = useMemo<Drive>(() => ({ termId, harness, viewer: null, confirm }), [termId, harness, confirm]);
  const hold = useHoldUntilDone({ termId, harness, cwd: row.cwd, project: row.project_slug, live, bracketPaste: row.bracket_paste_flag });
  const composer = useRef<ComposerHandle | null>(null);
  const [caption, setCaption] = useState<string | null>(null);
  const terminal = useRef(props.onTerminal);
  terminal.current = props.onTerminal;
  const showTerminal = useCallback((): void => terminal.current(), []);
  const openWith = useCallback(
    (text: string): void => {
      terminal.current(openedWith(text));
      leaveInPrompt(drive, text);
    },
    [drive],
  );
  // Read when a file is to be written: the agent may ask something by then.
  const blockedRef = useRef(blocked);
  blockedRef.current = blocked;
  const qc = useContext(QueryClientContext);
  useLayoutEffect(() => {
    if (!alive) return;
    return composeHere(termId, {
      insert: (text) => composer.current?.insert(text),
      send: (text) => composer.current?.send(text),
      openTerminal: (why) => terminal.current(why),
      refuses: () => {
        const now = liveRowOf(qc, termId);
        if (now === undefined ? !blockedRef.current : !rowAsks(now) || foundAnswered(now, termId)) return null;
        // The row may be old: "Try again" goes by what this finds.
        void asksNow(qc, termId, true);
        return "The agent waits for your answer.";
      },
      attached: (label, count) => composer.current?.attached(label, count),
    });
  }, [termId, alive, qc]);
  // A quote goes into the message too, where it is seen before it goes.
  const bracketsRef = useRef(row.bracket_paste_flag);
  bracketsRef.current = row.bracket_paste_flag;
  useEffect(
    () => (alive ? tellQuotePlace(termId, { field: () => composer.current, brackets: () => bracketsRef.current ?? null }) : undefined),
    [termId, alive],
  );

  const [panelEl, setPanelEl] = useState<HTMLDivElement | null>(null);
  const [box, setBox] = useState<HTMLDivElement | null>(null);
  const height = useBoxHeight(box);
  // A file dropped anywhere on the panel goes to the composer: the browser would open it in place of the page.
  const over = useFileDrop(panelEl, !phone, (files) => {
    if (composer.current) {
      // The keyboard goes with the drop, as in a terminal: what is typed next belongs to these files.
      composer.current.focus();
      composer.current.attachFiles(files);
    } else toast.err(DROP_NOT_TAKEN);
  });
  const fileRef = useRef<HTMLInputElement | null>(null);
  const view = useRef<ConvViewHandle | null>(null);
  const desktopFont = useTermFont();
  const [phoneFont] = useState(readFont);
  const focusComposer = useCallback((): void => composer.current?.focus(), []);
  const type = useCallback((text: string): void => composer.current?.type(text), []);
  useFocusIntent(termId, !phone && alive, focusComposer);
  const run = useConvRunHost({ termId, harness, state: convRunState(live, alive && bound !== undefined) });

  // Close lets go of the terminal too, if this tab holds it from an earlier look.
  const hideRef = useRef(false);
  const leave = (byFinger: boolean): void => {
    if (phone && popSheetEntry()) return;
    props.onClose?.(byFinger, phone && !hideRef.current);
  };
  const closeNow = (byFinger: boolean): void => {
    closeOpenTerminal(termId);
    leave(byFinger);
  };
  const close = (e: MouseEvent): void => closeNow(byTouch(e));
  const back = (): void => leave(false);
  const hide = (): void => {
    hideRef.current = true;
    leave(false);
  };
  const popSheetEntry = useSheetHistory(phone, back);
  const [detent, setDetent] = useState<Detent>("full");
  useVisualHeight(phone ? panelEl : null);
  useTouchGuard(phone ? panelEl : null);
  // The page's, as in the terminal: the switch between the two keeps it.
  const fs = useFullscreen(panelEl, phone);
  const hideBar = useHideBar();
  const phoneFullscreen = useToggleOrSay(fs, () => toast.info(FULLSCREEN_FAILED));
  const toggleWhole = useToggleWholeOrSay(fs, () => toast.info(FULLSCREEN_FAILED));

  const [moreActions] = useState(createMoreActions);
  const [moreOpen, setMoreOpen] = useState(false);
  const moreBtn = useRef<HTMLButtonElement | null>(null);
  const moreFromButton = useRef(false);
  const toggleMore = (): void => {
    if (moreOpen) return closeMore();
    moreFromButton.current = document.activeElement === moreBtn.current;
    setMoreOpen(true);
  };
  const closeMore = (): void => {
    restoreFocusAfterMore(moreBtn.current, moreFromButton.current);
    setMoreOpen(false);
  };
  const openAs = useOpenAs();
  const look = useTerminalLook(termId);
  const changeModel = useContext(ModelSwitchContext);
  const moveGroup = useContext(MoveGroupContext);
  const waysMenu = useContext(WaysMenuContext);

  const conversation = (
    <div className={`${phone ? "kb-term-phone__watch" : "kb-term__pane"}${look.className}`} {...look.attrs} ref={setBox}>
      {/* On the phone the class also takes the notice and the grip of the panels out of its way (needsYou.css, termShell.css). */}
      <div className={phone ? "kb-term-phone__conv kb-convpanel__view" : "kb-convpanel__view"} data-testid="convpanel-view">
        {height === null ? null : (
          <ConvRunContext.Provider value={run}>
            <ConvView
              ref={view}
              sid={sid}
              presumed={false}
              harness={harness}
              termId={termId}
              alone
              phone={phone}
              height={height}
              termFontPx={phone ? phoneFont : desktopFont}
              onClose={NOTHING}
              onFocusTerm={focusComposer}
              onType={type}
            />
          </ConvRunContext.Provider>
        )}
      </div>
      {/* On the phone an agent is a page of its own (`TermPane`). */}
      {phone ? null : <AgentLarge termId={termId} />}
      {phone ? null : <AttachStatus termId={termId} />}
      {over ? <DropHint /> : null}
    </div>
  );

  const idle = live !== undefined && !running && !blocked;
  const stopTitle = asks ? "The agent waits for your answer" : idle ? "The agent is not working" : "Stop the agent";
  const dock = alive ? (
    <div className="kb-drive kb-convpanel__dock" data-testid="kb-drive">
      {blocked && hubRow ? <Ask row={hubRow} harness={harness} onTerminal={showTerminal} /> : null}
      <WhenDoneBar termId={termId} count={row.when_done} goOn={row.go_on} place="foot" />
      <KeepsColours term={row} place="foot" />
      <SwitchedWay term={row} place="foot" />
      <GoOnHere termId={termId} place="foot" />
      <WayStartLine term={row} place="foot" />
      {phone ? <AttachStatus termId={termId} inFlow asks={blocked} /> : null}
      <Composer
        drive={drive}
        bracketPaste={row.bracket_paste_flag}
        blocked={blocked}
        bound={bound !== undefined}
        caption={caption}
        onCaption={setCaption}
        openWith={openWith}
        enterSends={!phone}
        hold={hold}
        handleRef={composer}
      />
      <div className="kb-convpanel__row" role="group" aria-label="Agent">
        {/* Unknown whether it works: one Esc to an agent that does not is harmless. */}
        <StopButton drive={drive} off={asks || idle} title={stopTitle} recheck={asks ? () => asksNow(qc, termId, true) : null} />
        {phone ? <CommandsOpener drive={drive} /> : null}
        <button type="button" className="kb-convpanel__btn kb-convpanel__btn--end" data-testid="convpanel-show-terminal" onClick={showTerminal}>
          <Icon.Terminal aria-hidden="true" />
          Show terminal
        </button>
      </div>
    </div>
  ) : (
    <div className="kb-drive kb-convpanel__dock" data-testid="kb-drive">
      <Over row={row} onTerminal={showTerminal} />
    </div>
  );

  const says = (
    <div className="kb-term__announce" role="status" aria-live="polite" data-testid="kb-term-announce">
      {announce}
    </div>
  );

  if (phone) {
    return createPortal(
      <Sheet
        open
        detent={detent}
        onDetentChange={setDetent}
        full="100dvh"
        title="Conversation"
        titleHidden
        slim
        onClose={back}
        ignoreEscape={terminalOwnsEscape}
        initialFocus={phonePanelFocus()}
      >
        <MoreActionsContext.Provider value={moreActions}>
          <div className="kb-term-phone" data-kb-term-root="" data-kb-alone="phone" data-testid="kb-terminal" ref={setPanelEl}>
            <TermHeader
              compact
              harness={harness}
              project={project}
              phase={phase}
              chips={chips}
              phone={{
                needsYou: blocked,
                working,
                contextPct,
                caption: row.pane_dead ? "ended" : LISTED_WORD,
                grid,
                switcher: props.switcher,
                binding: props.binding,
                mode: "watch",
                onMode: NOTHING,
                conversation: { open: true, toggle: showTerminal },
                moreOpen,
                onMore: toggleMore,
                moreRef: moreBtn,
                onClose: hide,
              }}
            />
            {conversation}
            {says}
            {/* In a box of its own, as the terminal's dock is: phone.css then leaves the home indicator's room to it. */}
            <div>{dock}</div>
            {moreOpen ? (
              <MoreSheet
                onClose={closeMore}
                store={moreActions}
                grid={grid}
                cropped={false}
                fullscreen={{ available: phoneFullscreenAvailable(document), on: fs.on, toggle: phoneFullscreen }}
                viewItems={[
                  { id: "show-terminal", label: "Show terminal", icon: "Terminal", onSelect: showTerminal },
                  ...(props.viewItems ?? []),
                  coloursItem(termId, look.kind),
                ]}
                onPanels={
                  openPanels
                    ? () => {
                        setMoreOpen(false);
                        openPanels(moreBtn.current);
                      }
                    : undefined
                }
                onRequestEnd={props.onRequestEnd}
                endRemove={props.endRemove}
                endPending={props.endPending}
              />
            ) : null}
          </div>
        </MoreActionsContext.Provider>
      </Sheet>,
      document.body,
    );
  }

  const verb = (list: readonly MoreVerb[], id: string): MoreVerb => list.find((v) => v.id === id) as MoreVerb;
  const item = (v: MoreVerb, testId: string, extra: Partial<Omit<Extract<MenuItem, { id: string }>, "id">> & { onSelect: () => void }): MenuItem => {
    const G = Icon[v.icon];
    return { id: v.id, label: v.label, icon: <G aria-hidden="true" />, ...(v.tone ? { tone: v.tone } : {}), ...extra, attrs: { ...extra.attrs, "data-testid": testId } };
  };
  const openFind = (): void => view.current?.openFind();
  const moreItems: MenuItem[] = [
    { id: "showTerminal", label: "Show terminal", icon: <Icon.Terminal aria-hidden="true" />, onSelect: showTerminal, attrs: { "data-testid": "kb-term-more-show-terminal" } },
    ...(props.headerActions
      ? [item(verb(VERBS_GROUP, "commands"), "kb-term-more-commands", { onSelect: () => panelEl?.querySelector<HTMLElement>('[data-testid="kb-term-commands-btn"]')?.click() })]
      : []),
    ...(changeModel ? [item(MODEL_VERB, "kb-term-more-model", { onSelect: changeModel })] : []),
    item(verb(VERBS_GROUP, "find"), "kb-term-more-find", { onSelect: openFind }),
    ...(alive ? [item(ATTACH_VERB, "kb-term-more-attach", { onSelect: () => fileRef.current?.click() })] : []),
    ...(waysMenu ? [item(FROM_EARLIER_VERB, "kb-term-more-from-earlier", { onSelect: waysMenu.openList })] : []),
    ...(waysMenu?.toEarlier ? [item(TO_EARLIER_VERB, "kb-term-more-to-earlier", { onSelect: waysMenu.toEarlier })] : []),
    item(verb(VERBS_GROUP, "fullscreen"), "kb-term-more-fullscreen", { label: fs.on ? "Exit full screen" : "Full screen", onSelect: fs.toggle }),
    ...(fs.whole
      ? [
          item(WHOLE_FULLSCREEN_VERB, "kb-term-more-fullscreen-whole", {
            ...(fs.whole.on ? { label: WHOLE_FULLSCREEN_OFF } : {}),
            onSelect: toggleWhole,
            attrs: { title: fs.whole.keys },
          }),
        ]
      : []),
    ...(fs.on
      ? [
          item(HIDE_BAR_VERB, "kb-term-more-hide-bar", {
            onSelect: () => setHideBar(!hideBar),
            attrs: { role: "menuitemcheckbox", "aria-checked": String(hideBar) },
          }),
        ]
      : []),
    ...(moveGroup ? [item(MOVE_GROUP_VERB, "kb-term-more-move-group", { onSelect: moveGroup })] : []),
    ...(props.onOpenBeside && !fs.on ? [item(verb(SPLIT_GROUP, "beside"), "kb-term-more-beside", { onSelect: props.onOpenBeside })] : []),
    ...(props.onSwapSides && !fs.on ? [item(verb(SPLIT_GROUP, "swapSides"), "kb-term-more-swap", { onSelect: props.onSwapSides })] : []),
    { rule: true },
    { heading: "View" },
    item(verb(VIEW_GROUP, "openAs"), "kb-term-open-as", {
      onSelect: () => setOpenAs(openAs === "conversation" ? "terminal" : "conversation"),
      attrs: { role: "menuitemcheckbox", "aria-checked": String(openAs === "conversation") },
    }),
    item(verb(VIEW_GROUP, "colours"), "kb-term-colours", {
      label: coloursLabel(look.kind),
      onSelect: () => chooseKind(termId, look.kind === "dark" ? "light" : "dark"),
    }),
    // The grid as the list has it; a terminal that does not say has no line.
    ...(grid
      ? [
          {
            id: "readouts",
            label: chipText(grid, trustedOwner(row, grid)),
            onSelect: NOTHING,
            disabled: true,
            className: "kb-term__readout",
            attrs: { "data-testid": "kb-term-more-readouts" },
          },
        ]
      : []),
    ...(fs.on || props.onRequestEnd ? [{ rule: true } as MenuItem] : []),
    ...(fs.on ? [item(CLOSE_VERB, "kb-term-more-close", { onSelect: () => closeNow(false) })] : []),
    ...(props.onRequestEnd
      ? [
          item(END_VERB, "kb-term-end", { label: endLabel(props.endRemove === true), onSelect: props.onRequestEnd, disabled: props.endPending === true }),
        ]
      : []),
  ];
  const bar: BarAct[] = [
    { id: "conversation", onClick: showTerminal, pressed: true, hint: "Press to show the terminal." },
    { id: "find", onClick: openFind },
    { id: "fullscreen", onClick: fs.toggle, pressed: fs.on, keys: fs.keys },
    ...(props.onRequestEnd
      ? [{ id: "end" as const, onClick: props.onRequestEnd, label: endLabel(props.endRemove === true), disabled: props.endPending === true }]
      : []),
  ];

  return (
    <div
      className="kb-term kb-convpanel"
      data-testid="kb-terminal"
      data-kb-alone="desktop"
      data-kb-term-fullscreen={fs.on ? "" : undefined}
      data-kb-cover={fs.ownCover ? "" : undefined}
      ref={setPanelEl}
      // F6 goes from the composer to the title bar and, from anywhere else in the pane, back, as in a terminal.
      onKeyDown={(e) => {
        if (!isLeaveKey(e)) return;
        e.preventDefault();
        if (!(e.target as Element).matches(".kb-drive__input")) return focusComposer();
        if (!focusFirstControl(e.currentTarget.querySelector(".kb-term__bar"))) focusBack(e.currentTarget, null);
      }}
    >
      <TermHeader
        harness={harness}
        project={project}
        phase={phase}
        caption={row.pane_dead ? exitText(row.exit_code) : undefined}
        chips={chips}
        actions={props.headerActions}
        compact={false}
        needsYou={blocked}
        working={working}
        fullscreen={fs.on}
        moreItems={moreItems}
        bar={bar}
      >
        <IconBtn label="Close" icon={<Icon.X aria-hidden="true" />} testId="kb-term-close" size="sm" className="kb-term__vbtn" attrs={{ "data-bar-verb": "close" }} onClick={close} />
      </TermHeader>
      {says}
      {conversation}
      {dock}
      <input
        ref={fileRef}
        type="file"
        multiple
        hidden
        data-testid="kb-term-file"
        onChange={(e) => {
          const picked = Array.from(e.target.files ?? []);
          e.target.value = "";
          if (picked.length === 0) return;
          composer.current?.focus();
          composer.current?.attachFiles(picked);
        }}
      />
    </div>
  );
}
