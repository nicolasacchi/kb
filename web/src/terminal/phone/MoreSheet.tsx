// PHUI-TERM - the phone More sheet: every verb the old title rows and the dock head carried, one tap away and
// in order of use. A bottom panel over the terminal (never in flow, so opening it resizes nothing and the
// xterm is never transformed), at most 75% of the visual viewport.
//
// It is NOT the shared `Sheet`: that one moves focus into its panel when it opens, and with direct typing on
// the focus lives on the input proxy, so the soft keyboard would drop and the viewport would jump. This panel
// follows `CommandSheet` instead: rows act on click after `pointerdown`/`mousedown` were cancelled (focus stays
// where it was), the panel takes focus only when nothing editable has it, and closing hands it back to the
// proxy (direct typing) or to the More button. It is modal all the same: its scrim lies over everything else, and
// Tab goes round inside it (a Tab typed into the proxy is still the program's).
// Android Back and Escape close it through `useTermLayer`. It owns no history entry in any browser: where there is
// no CloseWatcher (iOS) the terminal sheet owns the page's one entry (`useSheetHistory`) and this is a layer over it,
// so a Back closes More and leaves the terminal.
//
// The verbs live elsewhere: Fit/Release (dock), Commands (key bar) and Edit quick replies (replies) arrive
// through the phone-local action registry (`moreActions.ts`); text size and full screen are the panel's own
// and arrive as props, as does Panels (the shell's sheet); End and any host rows arrive as `onRequestEnd` /
// `menuItems`. Suggestions (the keyboard suggestions preference of KBDSUGG) is that preference's own store,
// read here directly.

import { useContext, useEffect, useRef, useState, type KeyboardEvent, type ReactNode, type Ref } from "react";
import { Icon } from "@kb/ui/icons";
import { WaysMenuContext } from "../ways/context";
import { FROM_EARLIER, SWITCH } from "../ways/waysModel";
import { refocusTermInput } from "../commands/palette/CommandList";
import { phoneIconGuide } from "./iconGuide";
import { kbdPlatform } from "./inputProxy";
import { useMoreActionsState, type MoreActionsStore } from "./moreActions";
import { usePhoneDirectPref, usePhoneSuggestOff } from "./phoneDirectPref";
import type { MoreItem } from "./moreItem";
import { EXPAND_LABEL, EXPAND_TITLE, type ExpandState, type KeyState } from "../expandKey";
import type { ExtraKey } from "../harnessCaps";
import { endLabel } from "../moreVerbs";
import { useTermLayer } from "./useSheetHistory";

export interface MoreSheetProps {
  onClose: () => void;
  store: MoreActionsStore;
  grid: { cols: number; rows: number } | null;
  cropped: boolean;
  /**
   * The terminal's text size. Absent: the terminal is not on show (its conversation is, alone), and what speaks of
   * its screen and its keys goes with it: the size, the keyboard suggestions, the guide to its icons.
   */
  font?: { size: number; canDown: boolean; canUp: boolean; down: () => void; up: () => void } | undefined;
  fullscreen: { available: boolean; on: boolean; toggle: () => void };
  /** Read mode, where the title bar's reading slot holds the Conversation view; absent = it is in the bar. */
  readMode?: { on: boolean; toggle: () => void } | undefined;
  /** Read mode only: back to the terminal first. Commands opens over the dock, which Read mode hides. */
  toDock?: (() => void) | undefined;
  /** Close More and open the panels sheet; the owner leaves the focus where it is. Absent = no panels here. */
  onPanels?: (() => void) | undefined;
  onRequestEnd?: (() => void) | undefined;
  /** The terminal has ended (or its row is stale): the last row removes it. */
  endRemove?: boolean | undefined;
  /** That request is on its way: the row is off. */
  endPending?: boolean | undefined;
  /**
   * Which view the terminal has, and how agents open. Above Commands, as Expand is: the sheet stands on its
   * bottom edge, so a row under Commands moves it.
   */
  viewItems?: readonly MoreItem[] | undefined;
  menuItems?: readonly MoreItem[] | undefined;
  /** TERMEXPAND: Ctrl-O to the agent. `send` returns whether the byte went out; the sheet closes only then. */
  expand?: { state: ExpandState; send: () => boolean } | undefined;
  /** The agent's keys that a phone cannot press. As `expand`: the sheet closes when the bytes went out. */
  extraKeys?: ExtraKeyRows | undefined;
}

export interface ExtraKeyRows {
  keys: readonly ExtraKey[];
  state: KeyState;
  send: (key: ExtraKey) => boolean;
}

/** The pointer rules every row shares: never take focus from the proxy or the composer. */
const keep = {
  onPointerDown: (e: { preventDefault(): void }) => e.preventDefault(),
  onMouseDown: (e: { preventDefault(): void }) => e.preventDefault(),
};

/** Tab from the last control goes to the first (Shift+Tab the other way), and from outside the panel into it. */
function wrapTab(e: { shiftKey: boolean; preventDefault(): void }, panel: HTMLElement): void {
  const controls = panel.querySelectorAll<HTMLElement>("button:not([disabled])");
  const first = controls[0];
  const last = controls[controls.length - 1];
  const at = document.activeElement;
  const atEdge = e.shiftKey ? at === first || at === panel : at === last;
  if (!atEdge && panel.contains(at)) return;
  e.preventDefault();
  (e.shiftKey ? last : first)?.focus();
}

interface RowProps {
  testId: string;
  icon: ReactNode;
  label: string;
  sub?: string | undefined;
  tone?: "warn" | undefined;
  pressed?: boolean | undefined;
  /** A switch row: `role="switch"` with this state (the sheet stays open when it is flipped). */
  checked?: boolean | undefined;
  disabled?: boolean | undefined;
  title?: string | undefined;
  buttonRef?: Ref<HTMLButtonElement>;
  onSelect: () => void;
}

function Row({ testId, icon, label, sub, tone, pressed, checked, disabled, title, buttonRef, onSelect }: RowProps) {
  return (
    <button
      ref={buttonRef}
      type="button"
      className={`kb-term-more__row${tone === "warn" ? " kb-term-more__row--warn" : ""}`}
      data-testid={testId}
      {...(checked !== undefined ? { role: "switch" as const, "aria-checked": checked } : { "aria-pressed": pressed })}
      disabled={disabled}
      title={title}
      {...keep}
      onClick={onSelect}
    >
      <span className="kb-term-more__ico" aria-hidden="true">
        {icon}
      </span>
      <span className="kb-term-more__txt">
        <span className="kb-term-more__label">{label}</span>
        {sub ? <span className="kb-term-more__sub">{sub}</span> : null}
      </span>
    </button>
  );
}

export function MoreSheet(props: MoreSheetProps) {
  const { onClose, store, grid, cropped, font, fullscreen, readMode, toDock, onPanels, onRequestEnd, endRemove, endPending, viewItems, menuItems, expand, extraKeys } = props;
  const ways = useContext(WaysMenuContext);
  const state = useMoreActionsState(store);
  // Keyboard suggestions only matter while direct typing is on, and only act on Android (KBDSUGG).
  const [directOn] = usePhoneDirectPref();
  const [suggestOff, setSuggestOff] = usePhoneSuggestOff();
  const suggestShown = font !== undefined && directOn && kbdPlatform(typeof navigator === "undefined" ? {} : navigator) !== "ios";
  const [view, setView] = useState<"menu" | "guide">("menu");
  const panel = useRef<HTMLDivElement | null>(null);
  /** The row that turns to the other view: Icon guide in the menu, Back in the guide. */
  const turn = useRef<HTMLButtonElement | null>(null);
  const seen = useRef(view);
  useTermLayer(true, onClose);
  // Focus goes into the panel only when nothing editable holds it: with direct typing the proxy keeps it
  // (soft keyboard up, viewport unchanged), and a composer keeps its caret. The same when the menu and the
  // guide change places: the pressed row is gone, so the focus goes to the row that leads back to it.
  useEffect(() => {
    const ae = document.activeElement;
    const editable = ae instanceof HTMLElement && (ae.tagName === "TEXTAREA" || ae.tagName === "INPUT" || ae.isContentEditable);
    const turned = seen.current !== view;
    seen.current = view;
    if (editable) return;
    if (turned) turn.current?.focus();
    else panel.current?.focus({ preventScroll: true });
  }, [view]);
  // A Tab pressed outside the panel (a composer kept its caret, a focused step was disabled) goes into it.
  useEffect(() => {
    const onTab = (e: globalThis.KeyboardEvent): void => {
      if (e.key !== "Tab" || e.defaultPrevented || !panel.current || panel.current.contains(document.activeElement)) return;
      wrapTab(e, panel.current);
    };
    document.addEventListener("keydown", onTab);
    return () => document.removeEventListener("keydown", onTab);
  }, []);

  const finish = (fn: () => void): (() => void) => () => {
    onClose();
    fn();
  };
  const onKeyDown = (e: KeyboardEvent<HTMLDivElement>): void => {
    if (e.key === "Tab") {
      // The terminal's own sheet, around this one, would take the round to its handle.
      e.stopPropagation();
      wrapTab(e, e.currentTarget);
      return;
    }
    if (e.key !== "Escape") return;
    e.preventDefault();
    e.stopPropagation();
    onClose();
  };

  const hostRow = (m: MoreItem): ReactNode => {
    const G = Icon[m.icon];
    return (
      <Row
        key={m.id}
        testId={`kb-term-more-item-${m.id}`}
        icon={<G />}
        label={m.label}
        tone={m.tone}
        checked={m.checked}
        onSelect={m.checked === undefined ? finish(m.onSelect) : m.onSelect}
      />
    );
  };

  const fit = state.grid;
  const commands = state.commands;
  return (
    <>
      <div className="kb-term-more__scrim" data-testid="kb-term-more-scrim" aria-hidden="true" {...keep} onClick={onClose} />
      {/* eslint-disable-next-line jsx-a11y/no-noninteractive-element-interactions */}
      <div
        ref={panel}
        className="kb-term-more"
        data-testid="kb-term-more-sheet"
        role="dialog"
        aria-modal="true"
        aria-label="More"
        tabIndex={-1}
        onKeyDown={onKeyDown}
      >
        <div className="kb-drive__sr" role="status" aria-live="polite" data-testid="kb-term-more-live">
          {cropped ? "Terminal is cropped" : ""}
        </div>
        {/* Keyed: without it the Back button's element lives on as the menu's first verb, with the focus on it. */}
        {view === "guide" ? (
          <div key="guide" className="kb-term-more__list" data-testid="kb-term-icon-guide">
            <Row testId="kb-term-icon-guide-back" buttonRef={turn} icon={<Icon.ArrowLeft />} label="Icon guide" sub="Back to More" onSelect={() => setView("menu")} />
            <ul className="kb-term-more__guide">
              {phoneIconGuide(readMode ? "conversation" : "read", onPanels !== undefined).map((g) => {
                const G = Icon[g.icon];
                return (
                  <li key={g.name} className="kb-term-more__guide-row">
                    <span className="kb-term-more__ico" aria-hidden="true">
                      <G />
                    </span>
                    <span className="kb-term-more__txt">
                      <span className="kb-term-more__label">{g.name}</span>
                      <span className="kb-term-more__sub">{g.what}</span>
                    </span>
                  </li>
                );
              })}
            </ul>
          </div>
        ) : (
          <div key="menu" className="kb-term-more__list">
            {fit ? (
              <Row
                testId="kb-term-more-fit"
                icon={<Icon.FitWindow />}
                label="Fit to phone"
                sub={grid ? `${grid.cols}x${grid.rows}, ${cropped ? "cropped" : "free"}` : undefined}
                disabled={fit.busy}
                onSelect={finish(fit.fit)}
              />
            ) : null}
            {fit?.release ? (
              <Row testId="kb-term-more-release" icon={<Icon.Swap />} label="Release grid" disabled={fit.busy} onSelect={finish(fit.release)} />
            ) : null}
            {font ? (
              <div className="kb-term-more__row kb-term-more__row--font" role="group" aria-label="Text size">
                <span className="kb-term-more__ico" aria-hidden="true">
                  <Icon.Type />
                </span>
                <span className="kb-term-more__txt">
                  <span className="kb-term-more__label">Text size</span>
                </span>
                <button
                  type="button"
                  className="kb-term-more__step"
                  data-testid="kb-term-phone-font-down"
                  aria-label="Smaller text"
                  title={`Smaller text, now ${font.size} px`}
                  disabled={!font.canDown}
                  {...keep}
                  onClick={font.down}
                >
                  <Icon.Minus aria-hidden="true" />
                </button>
                <span className="kb-term-more__size" data-testid="kb-term-phone-font-size">
                  {`${font.size} px`}
                </span>
                <button
                  type="button"
                  className="kb-term-more__step"
                  data-testid="kb-term-phone-font-up"
                  aria-label="Larger text"
                  title={`Larger text, now ${font.size} px`}
                  disabled={!font.canUp}
                  {...keep}
                  onClick={font.up}
                >
                  <Icon.Plus aria-hidden="true" />
                </button>
              </div>
            ) : null}
            {(viewItems ?? []).map(hostRow)}
            {/* WAYS-BUTTON: above Commands, as every row that is not always there. */}
            {ways ? <Row testId="kb-term-more-from-earlier" icon={<Icon.Fork />} label={FROM_EARLIER} onSelect={finish(ways.openList)} /> : null}
            {ways?.toEarlier ? <Row testId="kb-term-more-to-earlier" icon={<Icon.Undo />} label={SWITCH} onSelect={finish(ways.toEarlier)} /> : null}
            {readMode ? (
              <Row
                testId="kb-term-more-read"
                icon={<Icon.BookOpen />}
                label="Read mode"
                sub="Select the terminal's text"
                pressed={readMode.on}
                onSelect={finish(readMode.toggle)}
              />
            ) : null}
            {onPanels ? <Row testId="kb-term-more-panels" icon={<Icon.Panel />} label="Panels" onSelect={onPanels} /> : null}
            {state.replies ? (
              <Row testId="kb-term-more-replies" icon={<Icon.Pen />} label="Edit quick replies" onSelect={finish(state.replies)} />
            ) : null}
            {/* Above Commands on purpose: the panel is bottom-anchored, so a row below Commands moves it, and the
                phone commands-search e2e stops accepting typed characters when Commands sits one row higher. */}
            {expand?.state.offered ? (
              <Row
                testId="kb-term-phone-expand"
                icon={<Icon.Unfold />}
                label={EXPAND_LABEL}
                sub={expand.state.enabled ? undefined : expand.state.reason}
                title={EXPAND_TITLE}
                disabled={!expand.state.enabled}
                onSelect={() => {
                  if (expand.send()) onClose();
                }}
              />
            ) : null}
            {extraKeys?.keys.map((k) => {
              const G = Icon[k.icon];
              return (
                <Row
                  key={k.id}
                  testId={`kb-term-more-key-${k.id}`}
                  icon={<G />}
                  label={k.label}
                  sub={extraKeys.state.enabled ? undefined : extraKeys.state.reason}
                  disabled={!extraKeys.state.enabled}
                  onSelect={() => {
                    if (extraKeys.send(k)) onClose();
                  }}
                />
              );
            })}
            {commands ? (
              <Row
                testId="kb-term-more-commands"
                icon={<Icon.Commands />}
                label="Commands"
                onSelect={finish(() => {
                  toDock?.();
                  commands();
                })}
              />
            ) : null}
            {suggestShown ? (
              <Row
                testId="kb-term-more-suggest"
                icon={<Icon.Keyboard />}
                label="Suggestions"
                sub={suggestOff ? "Off: no suggestion bar or autocorrect" : "On"}
                checked={!suggestOff}
                onSelect={() => setSuggestOff(!suggestOff)}
              />
            ) : null}
            {(menuItems ?? []).map(hostRow)}
            {fullscreen.available ? (
              <Row
                testId="kb-term-phone-fullscreen"
                icon={fullscreen.on ? <Icon.Collapse /> : <Icon.Expand />}
                label={fullscreen.on ? "Exit full screen" : "Full screen"}
                onSelect={finish(fullscreen.toggle)}
              />
            ) : null}
            {font ? <Row testId="kb-term-more-guide" buttonRef={turn} icon={<Icon.Info />} label="Icon guide" onSelect={() => setView("guide")} /> : null}
            {onRequestEnd ? (
              <>
                <hr className="kb-term-more__rule" />
                <Row
                  testId="kb-term-end"
                  icon={endRemove ? <Icon.Trash /> : <Icon.Stop />}
                  label={endRemove ? endLabel(true) : "End terminal"}
                  tone="warn"
                  disabled={endPending}
                  onSelect={finish(onRequestEnd)}
                />
              </>
            ) : null}
          </div>
        )}
      </div>
    </>
  );
}

/**
 * Where focus goes when More closes. Opened with the keyboard on the More button (`fromButton`): back
 * to that button. Otherwise the proxy while direct typing is on (a tap never took the focus from it),
 * else the More button (only if focus was inside).
 */
export function restoreFocusAfterMore(moreButton: HTMLElement | null, fromButton = false): void {
  const proxy = document.querySelector<HTMLElement>("[data-kb-term-input]");
  const ae = document.activeElement;
  if (fromButton && moreButton) {
    moreButton.focus({ preventScroll: true });
    return;
  }
  if (proxy) {
    refocusTermInput();
    return;
  }
  const inside = !ae || ae === document.body || (ae instanceof HTMLElement && ae.closest(".kb-term-more") !== null);
  if (inside) moreButton?.focus({ preventScroll: true });
}
