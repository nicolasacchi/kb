// PHUI-TERM - the phone More sheet: every verb the old title rows and the dock head carried, one tap away and
// in order of use. A bottom panel over the terminal (never in flow, so opening it resizes nothing and the
// xterm is never transformed), at most 75% of the visual viewport.
//
// It is NOT the shared `Sheet`: that one moves focus into its panel when it opens, and with direct typing on
// the focus lives on the input proxy, so the soft keyboard would drop and the viewport would jump. This panel
// follows `CommandSheet` instead: rows act on click after `pointerdown`/`mousedown` were cancelled (focus stays
// where it was), the panel takes focus only when nothing editable has it, and closing hands it back to the
// proxy (direct typing) or to the More button. Android Back and Escape close it through `useCloseRequest`
// (a CloseWatcher, never a history entry); it deliberately owns no `useSheetHistory` entry, because the
// terminal sheet already owns the page's one entry and a second hook would ADOPT that entry, so a Back would
// close the whole panel instead of just this sheet.
//
// The verbs live elsewhere: Fit/Release (dock), Commands (key bar) and Edit quick replies (replies) arrive
// through the phone-local action registry (`moreActions.ts`); font size and full screen are the panel's own
// and arrive as props; End and any host rows arrive as `onRequestEnd` / `menuItems`. Suggestions (the keyboard
// suggestions preference of KBDSUGG) is that preference's own store, read here directly.

import { useEffect, useRef, useState, type KeyboardEvent, type ReactNode } from "react";
import { Icon } from "@kb/ui/icons";
import { useCloseRequest } from "@kb/ui/useCloseRequest";
import { refocusTermInput } from "../commands/palette/CommandList";
import { phoneIconGuide } from "./iconGuide";
import { kbdPlatform } from "./inputProxy";
import { useMoreActionsState, type MoreActionsStore } from "./moreActions";
import { usePhoneDirectPref, usePhoneSuggestOff } from "./phoneDirectPref";
import type { MoreItem } from "./moreItem";
import { EXPAND_LABEL, EXPAND_TITLE, type ExpandState } from "../expandKey";

export interface MoreSheetProps {
  onClose: () => void;
  store: MoreActionsStore;
  grid: { cols: number; rows: number } | null;
  cropped: boolean;
  font: { size: number; canDown: boolean; canUp: boolean; down: () => void; up: () => void };
  fullscreen: { available: boolean; on: boolean; toggle: () => void };
  /** Read mode, where the title bar's reading slot holds the Conversation view; absent = it is in the bar. */
  readMode?: { on: boolean; toggle: () => void } | undefined;
  onRequestEnd?: (() => void) | undefined;
  menuItems?: readonly MoreItem[] | undefined;
  /** TERMEXPAND: Ctrl-O to the agent. `send` returns whether the byte went out; the sheet closes only then. */
  expand?: { state: ExpandState; send: () => boolean } | undefined;
}

/** The pointer rules every row shares: never take focus from the proxy or the composer. */
const keep = {
  onPointerDown: (e: { preventDefault(): void }) => e.preventDefault(),
  onMouseDown: (e: { preventDefault(): void }) => e.preventDefault(),
};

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
  onSelect: () => void;
}

function Row({ testId, icon, label, sub, tone, pressed, checked, disabled, title, onSelect }: RowProps) {
  return (
    <button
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
  const { onClose, store, grid, cropped, font, fullscreen, readMode, onRequestEnd, menuItems, expand } = props;
  const state = useMoreActionsState(store);
  // Keyboard suggestions only matter while direct typing is on, and only act on Android (KBDSUGG).
  const [directOn] = usePhoneDirectPref();
  const [suggestOff, setSuggestOff] = usePhoneSuggestOff();
  const suggestShown = directOn && kbdPlatform(typeof navigator === "undefined" ? {} : navigator) !== "ios";
  const [view, setView] = useState<"menu" | "guide">("menu");
  const panel = useRef<HTMLDivElement | null>(null);
  useCloseRequest(true, onClose);
  // Focus goes into the panel only when nothing editable holds it: with direct typing the proxy keeps it
  // (soft keyboard up, viewport unchanged), and a composer keeps its caret.
  useEffect(() => {
    const ae = document.activeElement;
    const editable = ae instanceof HTMLElement && (ae.tagName === "TEXTAREA" || ae.tagName === "INPUT" || ae.isContentEditable);
    if (!editable) panel.current?.focus({ preventScroll: true });
  }, []);

  const finish = (fn: () => void): (() => void) => () => {
    onClose();
    fn();
  };
  const onKeyDown = (e: KeyboardEvent<HTMLDivElement>): void => {
    if (e.key !== "Escape") return;
    e.preventDefault();
    e.stopPropagation();
    onClose();
  };

  const fit = state.grid;
  return (
    <>
      <div className="kb-term-more__scrim" data-testid="kb-term-more-scrim" aria-hidden="true" {...keep} onClick={onClose} />
      {/* eslint-disable-next-line jsx-a11y/no-noninteractive-element-interactions */}
      <div
        ref={panel}
        className="kb-term-more"
        data-testid="kb-term-more-sheet"
        role="dialog"
        aria-modal="false"
        aria-label="More"
        tabIndex={-1}
        onKeyDown={onKeyDown}
      >
        <div className="kb-drive__sr" role="status" aria-live="polite" data-testid="kb-term-more-live">
          {cropped ? "Terminal is cropped" : ""}
        </div>
        {view === "guide" ? (
          <div className="kb-term-more__list" data-testid="kb-term-icon-guide">
            <Row testId="kb-term-icon-guide-back" icon={<Icon.ArrowLeft />} label="Icon guide" sub="Back to More" onSelect={() => setView("menu")} />
            <ul className="kb-term-more__guide">
              {phoneIconGuide(readMode ? "conversation" : "read").map((g) => {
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
          <div className="kb-term-more__list">
            {fit ? (
              <Row
                testId="kb-term-more-fit"
                icon={<Icon.Frame />}
                label="Fit to phone"
                sub={grid ? `${grid.cols}x${grid.rows}, ${cropped ? "cropped" : "free"}` : undefined}
                disabled={fit.busy}
                onSelect={finish(fit.fit)}
              />
            ) : null}
            {fit?.release ? (
              <Row testId="kb-term-more-release" icon={<Icon.Swap />} label="Release grid" disabled={fit.busy} onSelect={finish(fit.release)} />
            ) : null}
            <div className="kb-term-more__row kb-term-more__row--font" role="group" aria-label="Font size">
              <span className="kb-term-more__ico" aria-hidden="true">
                <Icon.Type />
              </span>
              <span className="kb-term-more__txt">
                <span className="kb-term-more__label">Font size</span>
              </span>
              <button
                type="button"
                className="kb-term-more__step"
                data-testid="kb-term-phone-font-down"
                aria-label="Smaller font"
                title="Smaller font"
                disabled={!font.canDown}
                {...keep}
                onClick={font.down}
              >
                <Icon.Minus aria-hidden="true" />
              </button>
              <span className="kb-term-more__size" data-testid="kb-term-phone-font-size">
                {font.size}
              </span>
              <button
                type="button"
                className="kb-term-more__step"
                data-testid="kb-term-phone-font-up"
                aria-label="Larger font"
                title="Larger font"
                disabled={!font.canUp}
                {...keep}
                onClick={font.up}
              >
                <Icon.Plus aria-hidden="true" />
              </button>
            </div>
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
            {state.replies ? (
              <Row testId="kb-term-more-replies" icon={<Icon.Pen />} label="Edit quick replies" onSelect={finish(state.replies)} />
            ) : null}
            {/* Above Commands on purpose: the panel is bottom-anchored, so a row below Commands moves it, and the
                phone commands-search e2e stops accepting typed characters when Commands sits one row higher. */}
            {expand?.state.offered ? (
              <Row
                testId="kb-term-phone-expand"
                icon={<Icon.Chevron />}
                label={EXPAND_LABEL}
                sub={expand.state.enabled ? undefined : expand.state.reason}
                title={EXPAND_TITLE}
                disabled={!expand.state.enabled}
                onSelect={() => {
                  if (expand.send()) onClose();
                }}
              />
            ) : null}
            {state.commands ? (
              <Row testId="kb-term-more-commands" icon={<Icon.Cmd />} label="Commands" onSelect={finish(state.commands)} />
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
            {(menuItems ?? []).map((m) => {
              const G = Icon[m.icon];
              return <Row key={m.id} testId={`kb-term-more-item-${m.id}`} icon={<G />} label={m.label} tone={m.tone} onSelect={finish(m.onSelect)} />;
            })}
            {fullscreen.available ? (
              <Row
                testId="kb-term-phone-fullscreen"
                icon={fullscreen.on ? <Icon.Collapse /> : <Icon.Expand />}
                label={fullscreen.on ? "Exit full screen" : "Full screen"}
                pressed={fullscreen.on}
                onSelect={finish(fullscreen.toggle)}
              />
            ) : null}
            <Row testId="kb-term-more-guide" icon={<Icon.Info />} label="Icon guide" onSelect={() => setView("guide")} />
            {onRequestEnd ? (
              <>
                <hr className="kb-term-more__rule" />
                <Row testId="kb-term-end" icon={<Icon.Stop />} label="End terminal" tone="warn" onSelect={finish(onRequestEnd)} />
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
