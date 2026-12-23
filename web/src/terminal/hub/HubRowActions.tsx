// HUBACT — the per-row actions of the Terminals hub: a direct Pin toggle, the
// End (live row) / Remove (ended row) button, and an "Actions" menu with
// Restart (ended rows), Duplicate, Rename and Copy attach command. Browser-local
// labels and pins (termPrefs) change through `onPrefs`, which the hub list
// uses to re-read them. The root is a plain flex box so the phone layout can
// place it; nothing here assumes a position. At the phone width (the same
// 860 px breakpoint the hub's phone CSS uses) the row shows ONE 44 px More
// button that opens a bottom sheet (PHUIHUB): Pin, Rename, Duplicate, Restart,
// Copy attach command and End/Remove, an icon on each, through the same handlers
// and testids, so the row link keeps the width the title needs.

import { useCallback, useEffect, useId, useRef, useState, type KeyboardEvent, type ReactElement } from "react";
import { useNavigate } from "react-router-dom";
import { Icon } from "@kb/ui/icons";
import { useIsMobile } from "../../hooks/useIsMobile";
import { formatBytes, pauseCopy } from "../pause/pauseCopy";
import { canPauseNow, canResume, endedKind } from "../pause/pauseModel";
import { resumeAndReport, usePauseActions } from "../pause/usePause";
import { HubSheet } from "./HubSheet";
import { MAX_LABEL_CHARS } from "./termPrefs";
import { isEndedRow, rowActions } from "./hubActions";
import { useHubRowActions } from "./useHubActions";
import type { HubRow } from "./termHub";
import "./hubActions.css";

/**
 * The thumbtack's drawn ink is only ~5 x 10 of its 16-unit box, against the More glyph's
 * ~12 wide, so the box is drawn larger than the 14 px default to match its visual weight.
 */
const PIN_PX = 18;

export function HubRowActions({
  row,
  onPrefs,
  onBusyChange,
}: {
  row: HubRow;
  onPrefs: () => void;
  /** PHUIHUB: true while a rename input or this row's sheet is open (the page hides its New session button). */
  onBusyChange?: (busy: boolean) => void;
}): ReactElement {
  const ctl = useHubRowActions(row, onPrefs);
  const acts = rowActions(row);
  const ended = isEndedRow(row);
  // BPH-S3: Resume (paused and killed rows), Keep running and Pause to free memory (live rows).
  const pauseCtl = usePauseActions();
  const navigate = useNavigate();
  const term = row.term;
  const kind = endedKind(term);
  const resumable = canResume(term);
  const pausable = !ended && canPauseNow(term);
  const kept = term.keep_running === true;
  const convSid = term.session_id ?? term.ended?.resume.resume_sid ?? null;
  const pauseBusy = pauseCtl.busy.has(term.id);
  const freed = formatBytes(term.memory?.anon_bytes);
  const pauseHint = pauseCopy.pauseMenuHint(freed);
  const doResume = (): Promise<void> => resumeAndReport(pauseCtl, term.id);
  const doKeep = (): Promise<void> => pauseCtl.keep(term.id, !kept);
  const doPause = (): Promise<void> =>
    pauseCtl.pause(term, { state: row.live?.state ?? null, blocked: row.live?.blocked === true });
  const openConversation = (): void => navigate(`/sessions/${encodeURIComponent(convSid ?? "")}`);
  const showConversation = (kind === "paused" || kind === "killed") && convSid !== null;
  // A resumable paused/killed row restarts through Resume, not through the old Restart.
  const showRestart = ended && !resumable;
  const phone = useIsMobile();
  // A holder that is not answering cannot hear End or Remove: both stay out of the menu while it is so.
  const canEnd = ctl.canEnd && (acts.end || acts.remove) && term.unresponsive !== true;
  const menuId = useId();
  const [open, setOpen] = useState(false);
  const [renaming, setRenaming] = useState(false);
  const root = useRef<HTMLDivElement | null>(null);
  const trigger = useRef<HTMLButtonElement | null>(null);
  const input = useRef<HTMLInputElement | null>(null);

  const busy = phone && (open || renaming);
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
    if (e.key !== "ArrowDown" && e.key !== "ArrowUp") return;
    e.preventDefault();
    const items = Array.from(
      root.current?.querySelectorAll<HTMLElement>('[role="menuitem"]:not([disabled])') ?? [],
    );
    if (items.length === 0) return;
    const at = items.indexOf(document.activeElement as HTMLElement);
    const next = e.key === "ArrowDown" ? (at + 1) % items.length : (at - 1 + items.length) % items.length;
    items[next]?.focus();
  };

  const pick = (fn: () => void | Promise<void>, refocus = true) => () => {
    close(refocus);
    void fn();
  };

  const saveName = (value: string) => {
    ctl.rename(value);
    setRenaming(false);
    queueMicrotask(() => trigger.current?.focus());
  };

  return (
    <div className="kb-hubact" ref={root} data-testid="hub-actions" data-term={row.term.id}>
      {renaming ? (
        <input
          ref={input}
          className="kb-hubact__input"
          data-testid="hub-rename-input"
          aria-label="Terminal label"
          placeholder={phone ? "Label (kept in this browser)" : undefined}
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
            aria-label={row.pinned ? "Unpin terminal" : "Pin terminal"}
            title={row.pinned ? "Unpin" : "Pin to the top (this browser only)"}
            onClick={ctl.pin}
          >
            <Icon.Pin aria-hidden="true" width={PIN_PX} height={PIN_PX} />
          </button>
          {canEnd ? (
            <button
              type="button"
              className="kb-hub__end kb-term__end"
              data-testid="kb-term-end"
              disabled={ctl.busy}
              onClick={() => void ctl.end()}
            >
              {ended ? "Remove" : "End"}
            </button>
          ) : null}
        </>
      )}
      <button
        ref={trigger}
        type="button"
        className="kb-hubact__btn"
        data-testid="hub-actions-menu"
        aria-label="Actions"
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
                  <Icon.Pin aria-hidden="true" />
                  <span>{kept ? pauseCopy.stopKeeping : pauseCopy.keepRunning}</span>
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
                  ctl.pin();
                }}
              >
                <Icon.Pin aria-hidden="true" />
                <span>{row.pinned ? "Unpin" : "Pin to the top"}</span>
              </button>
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
                onClick={() => {
                  dismiss();
                  void ctl.duplicate();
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
                  disabled={ctl.busy || !acts.restart.ok}
                  onClick={() => {
                    dismiss();
                    void ctl.restart();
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
                    {ended ? <Icon.Trash aria-hidden="true" /> : <Icon.Stop aria-hidden="true" />}
                    <span>{ended ? "Remove" : "End"}</span>
                  </button>
                </>
              ) : null}
            </div>
          )}
        </HubSheet>
      ) : null}
      {open && !phone ? (
        <div id={menuId} className="kb-hubact__menu" role="menu" aria-label="Terminal actions" onKeyDown={onMenuKey}>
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
              disabled={ctl.busy || !acts.restart.ok}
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
    </div>
  );
}
