// HUBACT — the per-row actions of the Terminals hub: a direct Pin toggle, the
// End / Remove button (Remove for a pane reported dead or a stale row, which is
// removed reap-only so one that answers is never ended; a live row reads End), and an "Actions" menu with
// Restart (ended rows), Review changes, Open beside, Move up / down (in a list
// that can be put in order), Move to group, Duplicate, Rename and Copy attach command.
// Open beside puts this terminal on one page with the one this tab looked at
// last (`split/`), and is disabled while there is none. Labels and pins are
// saved on the runner and show on every device; for a runner that cannot keep
// them they stay in this browser (termPrefs), a change of which is told
// through `onPrefs`. The root is a plain flex box, the slot named
// `hub-row-actions`, that the page places through `className`; nothing here
// assumes a position. At the phone width (the same
// 860 px breakpoint the hub's phone CSS uses) the row shows ONE 44 px More
// button that opens a bottom sheet (PHUIHUB): Review changes, Pin, Rename, Duplicate,
// Restart, Copy attach command and End/Remove, an icon on each, through the same handlers
// and testids, so the row link keeps the width the title needs.
// Every row has the same three controls, so each one's accessible name carries
// the terminal's title ("End <title>"); the visible word stays first in it. The
// pin is ONE toggle with one name: its state is `aria-pressed`, never the label.

import { useCallback, useContext, useEffect, useId, useRef, useState, type KeyboardEvent, type MouseEvent, type ReactElement } from "react";
import { useLocation, useNavigate } from "react-router-dom";
import { Icon } from "@kb/ui/icons";
import { useIsMobile } from "../../hooks/useIsMobile";
import { openChanges } from "../changesview/changesUrl";
import { prepareTerminal } from "../enginePool";
import { focusOnOpen, pressOf, type Press } from "../focusIntent";
import { besideAnchor, openBeside } from "../split/splitPage";
import { isFixed, keepsOrder } from "../order/ownOrder";
import { RowOrderContext } from "../order/useRowOrder";
import { formatBytes, pauseCopy } from "../pause/pauseCopy";
import { canPauseNow, canResume, endedKind } from "../pause/pauseModel";
import { GO_ON_LABEL, GO_ON_OFF_LABEL, GO_ON_TITLE, saysThatItFailed, useGoOnSwitch } from "../goOn/goOn";
import { RowLoad } from "../pause/RowLoad";
import { resumeAndReport, usePauseActions } from "../pause/usePause";
import { focusRowMenu } from "../groups/groupMoves";
import { MOVE_LABEL, MoveToGroup, moveRowProps } from "../groups/MoveToGroup";
import { useGroups } from "../groups/useGroups";
import { HubSheet } from "./HubSheet";
import { MAX_LABEL_CHARS } from "./termPrefs";
import { isEndedRow, rowActions } from "./hubActions";
import { useHubRowActions } from "./useHubActions";
import { FROM_HUB_STATE, type HubRow } from "./termHub";
import "./hubActions.css";

/**
 * The thumbtack's drawn ink is only ~5 x 10 of its 16-unit box, against the More glyph's
 * ~12 wide, so the box is drawn larger than the 14 px default to match its visual weight.
 */
const PIN_PX = 18;

/** Up or down in the list the row is in. */
const MOVES = [
  [-1, "Move up", "hub-act-up"],
  [1, "Move down", "hub-act-down"],
] as const;

/** The menu hangs under its row. It opens upwards when the window ends before it does and there is more room above. */
function placeMenu(menu: HTMLDivElement | null): void {
  const row = menu?.parentElement?.getBoundingClientRect();
  if (!menu || !row) return;
  const over = menu.getBoundingClientRect().bottom > window.innerHeight;
  if (over && row.top > window.innerHeight - row.bottom) menu.dataset.up = "";
}

export function HubRowActions({
  row,
  onPrefs,
  onBusyChange,
  className,
}: {
  row: HubRow;
  onPrefs: () => void;
  /** The class the page places the root with. */
  className?: string;
  /** PHUIHUB: true while a rename input or this row's sheet is open (the page hides its New session button). */
  onBusyChange?: (busy: boolean) => void;
}): ReactElement {
  const ctl = useHubRowActions(row, onPrefs);
  const acts = rowActions(row);
  // Filed under Completed (so Restart is offered): a dead pane, or a terminal that does not answer.
  const ended = isEndedRow(row);
  // BPH-S3: Resume (paused and killed rows), Keep running and Pause to free memory (live rows).
  const pauseCtl = usePauseActions();
  const navigate = useNavigate();
  const location = useLocation();
  const term = row.term;
  const kind = endedKind(term);
  const resumable = canResume(term);
  const pausable = !ended && canPauseNow(term);
  const kept = term.keep_running === true;
  const convSid = term.session_id ?? term.ended?.resume.resume_sid ?? null;
  const pauseBusy = pauseCtl.busy.has(term.id);
  const freed = formatBytes(term.memory?.anon_bytes);
  const pauseHint = pauseCopy.pauseMenuHint(freed);
  const goOn = useGoOnSwitch(term.id);
  const goesOn = term.go_on?.on === true;
  const canGoOn = !ended && saysThatItFailed(term.harness);
  const doGoOn = (): Promise<void> => goOn.set(!goesOn);
  const doResume = (): Promise<void> => resumeAndReport(pauseCtl, term.id);
  const doKeep = (): Promise<void> => pauseCtl.keep(term.id, !kept);
  const doPause = (): Promise<void> =>
    pauseCtl.pause(term, row.live ?? undefined);
  const openConversation = (): void => void navigate(`/sessions/${encodeURIComponent(convSid ?? "")}`);
  const doReview = (): void => openChanges(navigate, location, term.id);
  const showConversation = kind !== null && kind !== "ended" && convSid !== null;
  // A resumable row restarts through Resume, not through the old Restart.
  const showRestart = ended && !resumable;
  const endWord = acts.remove ? "Remove" : "End";
  const list = useContext(RowOrderContext);
  const order = list !== null && !ended && keepsOrder(row) ? list : null;
  const moveRow = (dir: 1 | -1): void => {
    order?.move(term.id, dir);
    focusRowMenu(term.id);
  };
  const pin = (): void => {
    // Its list stands still, so a pin alone would leave it where it is.
    if (!row.pinned && isFixed(row)) order?.toTop(term.id);
    ctl.pin();
  };
  const phone = useIsMobile();
  // A holder that is not answering cannot hear End or Remove: both stay out of the menu while it is so.
  const canEnd = ctl.canEnd && (acts.end || acts.remove) && term.unresponsive !== true;
  const menuId = useId();
  const [open, setOpen] = useState(false);
  const [renaming, setRenaming] = useState(false);
  // The page reads the groups; an older daemon has none, and then nothing here speaks of them.
  const { known: hasGroups } = useGroups(false);
  const [moving, setMoving] = useState(false);
  const root = useRef<HTMLDivElement | null>(null);
  const trigger = useRef<HTMLButtonElement | null>(null);
  const input = useRef<HTMLInputElement | null>(null);

  const busy = phone && (open || renaming || moving);
  const busyRef = useRef(onBusyChange);
  busyRef.current = onBusyChange;
  useEffect(() => {
    busyRef.current?.(busy);
    return () => busyRef.current?.(false);
  }, [busy]);

  const close = useCallback((refocus: boolean) => {
    setOpen(false);
    if (refocus) queueMicrotask(() => trigger.current?.focus());
  }, []);

  useEffect(() => {
    // The phone's sheet has its own focus and dismissal; only the popover needs these.
    if (!open || phone) return;
    const items = root.current?.querySelectorAll<HTMLElement>('[role="menuitem"]:not([disabled])');
    items?.[0]?.focus();
    const onDown = (e: Event) => {
      if (root.current && !root.current.contains(e.target as Node)) setOpen(false);
    };
    document.addEventListener("pointerdown", onDown);
    return () => document.removeEventListener("pointerdown", onDown);
  }, [open, phone]);

  useEffect(() => {
    if (renaming) {
      input.current?.focus();
      input.current?.select();
    }
  }, [renaming]);

  const onMenuKey = (e: KeyboardEvent<HTMLDivElement>) => {
    if (e.key === "Escape") {
      e.preventDefault();
      e.stopPropagation();
      close(true);
      return;
    }
    if (e.key === "Tab") {
      setOpen(false);
      return;
    }
    if (e.key !== "ArrowDown" && e.key !== "ArrowUp" && e.key !== "Home" && e.key !== "End") return;
    e.preventDefault();
    const items = Array.from(
      root.current?.querySelectorAll<HTMLElement>('[role="menuitem"]:not([disabled])') ?? [],
    );
    if (items.length === 0) return;
    const at = items.indexOf(document.activeElement as HTMLElement);
    const next =
      e.key === "Home"
        ? 0
        : e.key === "End"
          ? items.length - 1
          : e.key === "ArrowDown"
            ? (at + 1) % items.length
            : (at - 1 + items.length) % items.length;
    items[next]?.focus();
  };

  const pick = (fn: (press: Press) => void | Promise<void>, refocus = true) => (e: MouseEvent) => {
    // The menu goes with the press, and its button has the focus then.
    const press = pressOf(e, trigger.current);
    close(refocus);
    void fn(press);
  };

  // Read while the menu is open: which terminal was looked at last changes only with a page.
  const anchor = open && !phone ? besideAnchor(row.term.id) : null;

  const saveName = (value: string) => {
    ctl.rename(value);
    setRenaming(false);
    queueMicrotask(() => trigger.current?.focus());
  };

  return (
    <div
      className={className ? `kb-hubact ${className}` : "kb-hubact"}
      ref={root}
      data-testid="hub-actions"
      data-slot="hub-row-actions"
      data-term={row.term.id}
    >
      {renaming ? (
        <input
          ref={input}
          className="kb-hubact__input"
          data-testid="hub-rename-input"
          aria-label="Terminal label"
          // The name an empty field leaves in place; a row that carries a label falls back to another one.
          placeholder={
            phone || row.label
              ? row.term.label === undefined
                ? "Label (kept in this browser)"
                : "Label (same on every device)"
              : row.title
          }
          maxLength={MAX_LABEL_CHARS}
          defaultValue={row.label ?? ""}
          onKeyDown={(e) => {
            if (e.key === "Enter") {
              e.preventDefault();
              saveName(e.currentTarget.value);
            } else if (e.key === "Escape") {
              e.preventDefault();
              e.stopPropagation();
              setRenaming(false);
              queueMicrotask(() => trigger.current?.focus());
            }
          }}
          onBlur={() => setRenaming(false)}
        />
      ) : null}
      {phone ? null : (
        <>
          <button
            type="button"
            className="kb-hubact__btn kb-hubact__pin"
            data-testid="hub-pin"
            aria-pressed={row.pinned}
            aria-label={`Pin ${row.title}`}
            title={row.term.pinned === undefined ? "Pin to the top (this browser only)" : "Pin to the top"}
            onClick={pin}
          >
            <Icon.Pin aria-hidden="true" width={PIN_PX} height={PIN_PX} />
          </button>
          {canEnd ? (
            <button
              type="button"
              className="kb-hub__end kb-term__end"
              data-testid="kb-term-end"
              aria-label={`${endWord} ${row.title}`}
              disabled={ctl.busy}
              onClick={() => void ctl.end()}
            >
              {endWord}
            </button>
          ) : null}
        </>
      )}
      <button
        ref={trigger}
        type="button"
        className="kb-hubact__btn"
        data-testid="hub-actions-menu"
        aria-label={`Actions for ${row.title}`}
        aria-haspopup={phone ? "dialog" : "menu"}
        aria-expanded={open}
        aria-controls={open && !phone ? menuId : undefined}
        onClick={() => setOpen((v) => !v)}
        onKeyDown={(e) => {
          if (e.key === "ArrowDown" && !open) {
            e.preventDefault();
            setOpen(true);
          }
        }}
      >
        <Icon.More aria-hidden="true" />
      </button>
      {open && phone ? (
        <HubSheet title={`${row.title} actions`} id="kb-hub-row-sheet" onClose={() => close(false)}>
          {({ dismiss }) => (
            <div className="kb-hubsheet" role="group" aria-label="Terminal actions" data-testid="hub-row-sheet">
              {!ended ? <RowLoad id={term.id} /> : null}
              {resumable ? (
                <button
                  type="button"
                  className="kb-hubsheet__item"
                  data-testid="hub-act-resume"
                  disabled={pauseBusy}
                  onClick={() => {
                    dismiss();
                    void doResume();
                  }}
                >
                  <Icon.Play aria-hidden="true" />
                  <span>{pauseCopy.resume}</span>
                </button>
              ) : null}
              {showConversation ? (
                <button
                  type="button"
                  className="kb-hubsheet__item"
                  data-testid="hub-act-conversation"
                  onClick={() => dismiss(openConversation)}
                >
                  <Icon.Comment aria-hidden="true" />
                  <span>{pauseCopy.openConversation}</span>
                </button>
              ) : null}
              {acts.review ? (
                <button
                  type="button"
                  className="kb-hubsheet__item"
                  data-testid="hub-act-review"
                  // After the sheet is gone: its focus restore must not take the keyboard from the view.
                  onClick={() => dismiss(doReview)}
                >
                  <Icon.Branch aria-hidden="true" />
                  <span>Review changes</span>
                </button>
              ) : null}
              {!ended ? (
                <button
                  type="button"
                  className="kb-hubsheet__item"
                  data-testid="hub-act-keep"
                  aria-pressed={kept}
                  disabled={pauseBusy}
                  onClick={() => {
                    dismiss();
                    void doKeep();
                  }}
                >
                  <Icon.Lock aria-hidden="true" />
                  <span>{kept ? pauseCopy.stopKeeping : pauseCopy.keepRunning}</span>
                </button>
              ) : null}
              {canGoOn ? (
                <button
                  type="button"
                  className="kb-hubsheet__item"
                  data-testid="hub-act-go-on"
                  aria-pressed={goesOn}
                  disabled={goOn.busy}
                  onClick={() => {
                    dismiss();
                    void doGoOn();
                  }}
                >
                  <Icon.Clock aria-hidden="true" />
                  <span>
                    {goesOn ? GO_ON_OFF_LABEL : GO_ON_LABEL}
                    <span className="kb-hubact__why"> (after a limit or an error)</span>
                  </span>
                </button>
              ) : null}
              {pausable ? (
                <button
                  type="button"
                  className="kb-hubsheet__item"
                  data-testid="hub-act-pause"
                  disabled={pauseBusy}
                  onClick={() => {
                    dismiss();
                    void doPause();
                  }}
                >
                  <Icon.Pause aria-hidden="true" />
                  <span>
                    {pauseCopy.pauseMenu}
                    {pauseHint !== "" ? <span className="kb-hubact__why"> ({pauseHint})</span> : null}
                  </span>
                </button>
              ) : null}
              <button
                type="button"
                className="kb-hubsheet__item"
                data-testid="hub-pin"
                data-pinned={row.pinned ? "1" : "0"}
                onClick={() => {
                  dismiss();
                  pin();
                }}
              >
                <Icon.Pin aria-hidden="true" />
                <span>{row.pinned ? "Unpin" : "Pin to the top"}</span>
              </button>
              {order === null
                ? null
                : MOVES.map(([dir, label, id]) => (
                    <button
                      key={id}
                      type="button"
                      className="kb-hubsheet__item"
                      data-testid={id}
                      disabled={!order.canMove(term.id, dir)}
                      onClick={() => dismiss(() => moveRow(dir))}
                    >
                      {dir === -1 ? <Icon.ArrowUp aria-hidden="true" /> : <Icon.ArrowDown aria-hidden="true" />}
                      <span>{label}</span>
                    </button>
                  ))}
              {hasGroups ? (
                <button
                  type="button"
                  className="kb-hubsheet__item"
                  data-testid="hub-act-move"
                  onClick={() => dismiss(() => setMoving(true))}
                >
                  <Icon.Group aria-hidden="true" />
                  <span>{MOVE_LABEL}</span>
                </button>
              ) : null}
              <button
                type="button"
                className="kb-hubsheet__item"
                data-testid="hub-act-rename"
                // After the sheet is gone: its focus restore must not blur the input it opens.
                onClick={() => dismiss(() => setRenaming(true))}
              >
                <Icon.Pen aria-hidden="true" />
                <span>Rename</span>
              </button>
              <button
                type="button"
                className="kb-hubsheet__item"
                data-testid="hub-act-duplicate"
                disabled={ctl.busy || !acts.duplicate}
                onClick={(e) => {
                  dismiss();
                  void ctl.duplicate(pressOf(e));
                }}
              >
                <Icon.Fork aria-hidden="true" />
                <span>Duplicate</span>
              </button>
              {showRestart ? (
                <button
                  type="button"
                  className="kb-hubsheet__item"
                  data-testid="hub-act-restart"
                  disabled={ctl.busy || (!acts.restart.ok && acts.restart.door === null)}
                  onClick={(e) => {
                    dismiss();
                    void ctl.restart(pressOf(e));
                  }}
                >
                  <Icon.Refresh aria-hidden="true" />
                  <span>
                    Restart
                    {!acts.restart.ok ? <span className="kb-hubact__why"> ({acts.restart.why})</span> : null}
                  </span>
                </button>
              ) : null}
              <button
                type="button"
                className="kb-hubsheet__item"
                data-testid="hub-act-copy"
                disabled={acts.attachText === null}
                onClick={() => {
                  dismiss();
                  void ctl.copyAttach();
                }}
              >
                <Icon.Copy aria-hidden="true" />
                <span>Copy attach command</span>
              </button>
              {canEnd ? (
                <>
                  <hr className="kb-hubsheet__rule" />
                  <button
                    type="button"
                    className="kb-hubsheet__item kb-hubsheet__item--warn"
                    data-testid="kb-term-end"
                    disabled={ctl.busy}
                    onClick={() => {
                      dismiss();
                      void ctl.end();
                    }}
                  >
                    {acts.remove ? <Icon.Trash aria-hidden="true" /> : <Icon.Stop aria-hidden="true" />}
                    <span>{endWord}</span>
                  </button>
                </>
              ) : null}
            </div>
          )}
        </HubSheet>
      ) : null}
      {open && !phone ? (
        <div
          ref={placeMenu}
          id={menuId}
          className="kb-hubact__menu"
          role="menu"
          aria-label="Terminal actions"
          onKeyDown={onMenuKey}
        >
                    {resumable ? (
            <button
              type="button"
              role="menuitem"
              className="kb-hubact__item"
              data-testid="hub-act-resume"
              disabled={pauseBusy}
              onClick={pick(doResume)}
            >
              {pauseCopy.resume}
            </button>
          ) : null}
          {showConversation ? (
            <button
              type="button"
              role="menuitem"
              className="kb-hubact__item"
              data-testid="hub-act-conversation"
              onClick={pick(openConversation)}
            >
              {pauseCopy.openConversation}
            </button>
          ) : null}
          {acts.review ? (
            <button
              type="button"
              role="menuitem"
              className="kb-hubact__item"
              data-testid="hub-act-review"
              onClick={pick(doReview, false)}
            >
              Review changes
            </button>
          ) : null}
          {!ended ? (
            <button
              type="button"
              role="menuitem"
              className="kb-hubact__item"
              data-testid="hub-act-keep"
              aria-pressed={kept}
              disabled={pauseBusy}
              onClick={pick(doKeep)}
            >
              {kept ? pauseCopy.stopKeeping : pauseCopy.keepRunning}
            </button>
          ) : null}
          {canGoOn ? (
            <button
              type="button"
              role="menuitem"
              className="kb-hubact__item"
              data-testid="hub-act-go-on"
              aria-pressed={goesOn}
              disabled={goOn.busy}
              title={GO_ON_TITLE}
              onClick={pick(doGoOn)}
            >
              {goesOn ? GO_ON_OFF_LABEL : GO_ON_LABEL}
            </button>
          ) : null}
          {pausable ? (
            <button
              type="button"
              role="menuitem"
              className="kb-hubact__item"
              data-testid="hub-act-pause"
              disabled={pauseBusy}
              title={pauseHint === "" ? undefined : pauseHint}
              onClick={pick(doPause)}
            >
              {pauseCopy.pauseMenu}
              {pauseHint !== "" ? <span className="kb-hubact__why"> ({pauseHint})</span> : null}
            </button>
          ) : null}
          {showRestart ? (
            <button
              type="button"
              role="menuitem"
              className="kb-hubact__item"
              data-testid="hub-act-restart"
              disabled={ctl.busy || (!acts.restart.ok && acts.restart.door === null)}
              title={acts.restart.ok ? "Resume this session in the same directory" : acts.restart.why}
              onClick={pick(ctl.restart)}
            >
              Restart
              {!acts.restart.ok ? <span className="kb-hubact__why"> ({acts.restart.why})</span> : null}
            </button>
          ) : null}
          <button
            type="button"
            role="menuitem"
            className="kb-hubact__item"
            data-testid="hub-act-beside"
            disabled={anchor === null}
            title={anchor === null ? undefined : "Open it next to the terminal you looked at last"}
            onClick={(e) => {
              if (anchor === null) return;
              focusOnOpen(e, row.term.id);
              prepareTerminal(row.term.id);
              openBeside(navigate, anchor, row.term.id, { state: FROM_HUB_STATE });
            }}
          >
            Open beside
            {anchor === null ? <span className="kb-hubact__why"> (open another terminal first)</span> : null}
          </button>
          {order === null
            ? null
            : MOVES.map(([dir, label, id]) => (
                <button
                  key={id}
                  type="button"
                  role="menuitem"
                  className="kb-hubact__item"
                  data-testid={id}
                  disabled={!order.canMove(term.id, dir)}
                  onClick={pick(() => moveRow(dir))}
                >
                  {label}
                </button>
              ))}
          {hasGroups ? (
            <button
              type="button"
              role="menuitem"
              className="kb-hubact__item"
              data-testid="hub-act-move"
              onClick={pick(() => setMoving(true), false)}
            >
              {MOVE_LABEL}
            </button>
          ) : null}
          <button
            type="button"
            role="menuitem"
            className="kb-hubact__item"
            data-testid="hub-act-duplicate"
            disabled={ctl.busy || !acts.duplicate}
            onClick={pick(ctl.duplicate)}
          >
            Duplicate
          </button>
          <button
            type="button"
            role="menuitem"
            className="kb-hubact__item"
            data-testid="hub-act-rename"
            onClick={pick(() => setRenaming(true), false)}
          >
            Rename
          </button>
          <button
            type="button"
            role="menuitem"
            className="kb-hubact__item"
            data-testid="hub-act-copy"
            disabled={acts.attachText === null}
            title={acts.attachText === null ? "This terminal id is not a plain token" : undefined}
            onClick={pick(ctl.copyAttach)}
          >
            Copy attach command
          </button>
        </div>
      ) : null}
      {moving ? (
        <MoveToGroup
          {...moveRowProps(row)}
          onClose={() => {
            setMoving(false);
            focusRowMenu(row.term.id);
          }}
        />
      ) : null}
    </div>
  );
}
