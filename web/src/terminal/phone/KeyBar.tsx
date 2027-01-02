// T18 — the key bar: the keys a phone keyboard does not have.
//
// It NEVER takes focus (a focus move pops the soft keyboard and drops the
// composer): every button calls `preventDefault()` on both `pointerdown` and
// `mousedown`, and carries `tabIndex={-1}`. The keys scroll sideways, so a button
// acts on `click` (`useTapPress`): a swipe scrolls and sends nothing. Keys are
// sent as NAMES only (`keys.ts`). Ctrl-C and Ctrl-D must be HELD (600 ms) so a stray tap
// cannot interrupt the harness. CMDSHEET: a held `/` and the More sheet's Commands row open the
// command sheet (the effective catalogue, `CommandSheet`), whose entries ride the
// palette's own send paths; a tapped `/` still sends the literal key.
//
// PHUI-TERM layout: Type directly is pinned left (with direct typing on, Attach files and Paste beside it), the keys scroll in the middle (Esc, Ctrl-C and the
// arrows first, so interrupt is always visible), Enter is pinned right behind a hairline, apart from Backspace.

import { useCallback, useEffect, useState, useSyncExternalStore } from "react";
import { Icon } from "@kb/ui/icons";
import { toast } from "../../lib/toast";
import { tellOnce } from "../inputLine";
import { CAPTION } from "./planSend";
import { DriveError, pressEnter, sendKey, type Drive } from "./driveApi";
import { CommandSheet } from "./CommandSheet";
import { DirectHint } from "./DirectHint";
import { IconBtn } from "./IconBtn";
import { useRegisterMoreAction } from "./moreActions";
import { usePhoneDirectPref } from "./phoneDirectPref";
import { KEYBAR_KEYS, NAV_KEY_NAMES, SHIFT_ENTER, ctrlArrowBytes, keyBytes, navKeyBytes, type KeyName, type NavKeyName } from "./keys";
import { useDirectInput } from "./directInput";
import { needsConfirm } from "./guards";
import { askGuard } from "./leftConfirm";
import { guardCtx } from "./lineFact";
import type { StickyMods } from "./stickyMods";
import { useHoldConfirm } from "./useHoldConfirm";
import { useTapPress } from "./useTapPress";

const KEY_ICONS = {
  ArrowUp: Icon.ArrowUp,
  ArrowDown: Icon.ArrowDown,
  ArrowLeft: Icon.ArrowLeft,
  Arrow: Icon.Arrow,
  Backspace: Icon.Backspace,
  Tab: Icon.Tab,
  Enter: Icon.Enter,
  Minus: Icon.Minus,
} as const;

export const CTRL_C_HOLD_MS = 600;
export const SLASH_HOLD_MS = 450;

export interface KeyBarProps {
  drive: Drive;
  /** The composer's caption line (shared so a refused Enter shows where the operator is looking). */
  onCaption: (text: string | null) => void;
  /** A key or menu entry went to the session (the OSC 52 typing clock). */
  onTyped?: () => void;
  /** POLISH2 — receives the span the landscape quick replies render into (end of the key row). */
  repliesRef?: (el: HTMLElement | null) => void;
  /** PHIN3: open the Long message sheet; the key shows only with direct typing effective. */
  onLong?: () => void;
  /** ATTACH: choose files, or paste what the clipboard holds. Their keys show only with direct typing effective. */
  onAttach?: () => void;
  onPaste?: () => void;
}

/** More keys sit past the right edge of the scrolling row (a pixel of slack). */
export function moreToRight(el: { scrollLeft: number; clientWidth: number; scrollWidth: number }): boolean {
  return el.clientWidth > 0 && el.scrollLeft + el.clientWidth < el.scrollWidth - 1;
}

/** Report a failed Drive call: a toast (invariant #32), never a silent catch. Keys that failed together say it once. */
function failed(e: unknown): void {
  if (tellOnce(e)) toast.err(e instanceof DriveError ? e.detail : "Could not reach the terminal");
}

/** A button that never moves focus; `act` runs on a tap. An icon key is icon-only: it names itself on a long press. */
function NoFocusButton(props: {
  label: string;
  aria: string;
  testId: string;
  act: () => void;
  wide?: boolean;
  icon?: keyof typeof KEY_ICONS;
  primary?: boolean;
}) {
  const tap = useTapPress();
  const press = tap(props.testId, props.act, props.icon !== undefined);
  const cls = `kb-drive__key${props.wide ? " kb-drive__key--wide" : ""}`;
  if (props.icon) {
    const G = KEY_ICONS[props.icon];
    return (
      <IconBtn
        tabIndex={-1}
        className={cls}
        testId={props.testId}
        label={props.aria}
        icon={<G aria-hidden="true" />}
        {...(props.primary ? { "data-primary": "1" } : {})}
        {...press}
      />
    );
  }
  return (
    <button
      type="button"
      tabIndex={-1}
      className={cls}
      data-testid={props.testId}
      aria-label={props.aria}
      {...press}
    >
      {props.label}
    </button>
  );
}

/**
 * PHUI-TERM - Type directly, pinned at the left of the bar (it used to be a row of the dock head). Same
 * three honest states as before (PHONEMIN2): pref on but not effective (no live sendInput, or not Watch) is
 * `data-direct="paused"`. The name is stable; `aria-pressed` carries the state.
 */
function DirectToggle({ effective }: { effective: boolean }) {
  const [directOn, setDirectOn] = usePhoneDirectPref();
  const paused = directOn && !effective;
  const tap = useTapPress();
  return (
    <IconBtn
      tabIndex={-1}
      className="kb-drive__key kb-drive__direct-toggle"
      testId="kb-drive-direct-toggle"
      label="Type directly in the terminal"
      icon={<Icon.Keyboard aria-hidden="true" />}
      aria-pressed={directOn && effective}
      data-direct={paused ? "paused" : directOn ? "on" : "off"}
      // Never steals focus: the soft keyboard and the proxy keep theirs.
      {...tap("direct", () => setDirectOn(!directOn), true)}
    />
  );
}

/**
 * PHIN2 - the sticky Ctrl button (direct typing only): one tap arms it for the next key from the
 * bar or the soft keyboard, a double tap locks it, another tap releases. Like every bar button it
 * acts on a tap and never takes focus.
 */
function StickyCtrl({ mods }: { mods: StickyMods }) {
  const state = useSyncExternalStore(mods.subscribe, mods.getState, mods.getState);
  const tap = useTapPress();
  return (
    <button
      type="button"
      tabIndex={-1}
      className="kb-drive__key kb-drive__key--mod"
      data-testid="kb-drive-key-ctrl"
      data-mod={state === "off" ? undefined : state}
      aria-pressed={state !== "off"}
      aria-label={state === "locked" ? "Control, locked" : "Control, applies to the next key"}
      {...tap("ctrl", () => mods.tap())}
    >
      {state === "locked" ? "Ctrl lock" : "Ctrl"}
    </button>
  );
}

export function KeyBar({ drive, onCaption, onTyped, repliesRef, onLong, onAttach, onPaste }: KeyBarProps) {
  // PHIN2: non-null = direct typing is on, so keys ride the proxy's WS input path (REST otherwise).
  const direct = useDirectInput();
  const tap = useTapPress();
  const [menuOpen, setMenuOpen] = useState(false);
  // PHUI-TERM: the More sheet's Commands row opens this same sheet (the Slash hold is the gesture).
  useRegisterMoreAction("commands", () => setMenuOpen(true));
  // The row scrolls (11 keys do not fit a phone): say so with a fade on the
  // side that has more, instead of a key cut in half with no hint.
  const [keysEl, setKeysEl] = useState<HTMLDivElement | null>(null);
  const [more, setMore] = useState(false);
  const measureMore = useCallback((): void => {
    if (keysEl) setMore(moreToRight(keysEl));
  }, [keysEl]);
  useEffect(() => {
    measureMore();
    if (!keysEl || typeof ResizeObserver === "undefined") return;
    const ro = new ResizeObserver(measureMore);
    ro.observe(keysEl);
    // The reply host grows when the chips land in it (or the list is edited).
    const host = keysEl.querySelector(".kb-drive__replies-host");
    if (host) ro.observe(host);
    return () => ro.disconnect();
  }, [keysEl, measureMore]);

  /** Direct typing: the key's raw bytes over the shared WS path, a latched Ctrl applied. */
  const sendDirect = (d: NonNullable<typeof direct>, key: KeyName): void => {
    onCaption(null);
    // The latch belongs to the key tapped now, whether or not the Left guard then asks.
    const ctrl = d.mods.consume();
    const go = (): void => {
      const bytes = (ctrl ? ctrlArrowBytes(key) : null) ?? keyBytes(key, d.appCursor());
      if (!d.send(bytes)) {
        failed(new Error("not live"));
        return;
      }
      d.line.feed(bytes);
      d.line.elsewhere();
      onTyped?.();
    };
    const copy = needsConfirm(drive.harness, { kind: "key", key }, guardCtx(drive.termId));
    if (copy === null) go();
    else void askGuard(drive.confirm, copy, drive.termId, key).then((ok) => (ok ? go() : undefined), failed);
  };

  /**
   * PHINPREF - raw bytes that are not a REST key name (Shift+Enter, Home, End, ...): a latched Ctrl is
   * consumed and the key goes plain. The typed-line mirror is neither fed nor reset (it ignores
   * escape sequences by design), so a pending `/bg` still asks on the next Enter.
   */
  const sendRaw = (d: NonNullable<typeof direct>, bytes: string): void => {
    onCaption(null);
    d.mods.consume();
    if (!d.send(bytes)) {
      failed(new Error("not live"));
      return;
    }
    d.line.elsewhere();
    onTyped?.();
  };

  const NAV_LABELS: Readonly<Record<NavKeyName, { label: string; aria: string }>> = {
    Home: { label: "Home", aria: "Home" },
    End: { label: "End", aria: "End" },
    PgUp: { label: "PgUp", aria: "Page up" },
    PgDn: { label: "PgDn", aria: "Page down" },
    Delete: { label: "Del", aria: "Delete" },
  };

  const send = (key: KeyName): void => {
    if (direct) {
      sendDirect(direct, key);
      return;
    }
    onCaption(null);
    sendKey(drive, key).then(
      (r) => {
        if (r.kind !== "sent") return;
        onTyped?.();
      },
      failed,
    );
  };

  const enter = (): void => {
    onCaption(null);
    if (direct) {
      // The same Enter the proxy runs: the shared line mirror decides whether a typed /bg asks first.
      direct.mods.consume();
      direct.line.enter(() => {
        if (!direct.send("\r")) {
          failed(new Error("not live"));
          return false;
        }
        direct.line.elsewhere();
        onTyped?.();
        return true;
      });
      return;
    }
    pressEnter(drive).then(
      () => onTyped?.(),
      (e: unknown) => {
        // A 409 is the runner saying "not now" (blocked, paste-only, busy):
        // an answer, not a failure — shown where the composer shows its own.
        if (e instanceof DriveError && e.status === 409) onCaption(CAPTION.enterRefused(e.detail));
        else failed(e);
      },
    );
  };

  const ctrlC = useHoldConfirm(CTRL_C_HOLD_MS, {
    onHold: () => send("C-c"),
    onTap: () => onCaption(CAPTION.holdCtrlC),
  });

  // Ctrl-D ends a shell or a harness: a hold, like Ctrl-C.
  const ctrlD = useHoldConfirm(CTRL_C_HOLD_MS, {
    onHold: () => send("C-d"),
    onTap: () => onCaption(CAPTION.holdCtrlD),
  });

  const slash = useHoldConfirm(SLASH_HOLD_MS, {
    onHold: () => setMenuOpen(true),
    onTap: () => send("Slash"),
  });

  const enterKey = KEYBAR_KEYS.find((k) => k.name === "Enter");
  const middle = KEYBAR_KEYS.filter((k) => k.name !== "Enter");

  return (
    // BPHONE: the sheet is a sibling of the toolbar (a dialog is not a toolbar item); the wrap is
    // the positioning box the sheet and the first-run hint float above.
    <div className="kb-drive__keybar-wrap">
      {menuOpen ? <CommandSheet drive={drive} onClose={() => setMenuOpen(false)} onTyped={onTyped} /> : null}
      <DirectHint />
      <div className="kb-drive__keybar" data-testid="kb-drive-keybar" role="toolbar" aria-label="Terminal keys">
        <DirectToggle effective={direct !== null} />
        {direct && onAttach ? (
          <IconBtn
            tabIndex={-1}
            className="kb-drive__key"
            testId="kb-drive-key-attach"
            label="Attach files"
            icon={<Icon.Paperclip aria-hidden="true" />}
            {...tap("attach", onAttach, true)}
          />
        ) : null}
        {direct && onPaste ? (
          <NoFocusButton label="Paste" aria="Paste from the clipboard" testId="kb-drive-key-paste" act={onPaste} />
        ) : null}
        <div
          className="kb-drive__keys"
          data-testid="kb-drive-keys"
          data-more={more ? "right" : undefined}
          ref={setKeysEl}
          onScroll={measureMore}
        >
          {middle.map((k) => {
            if (k.name === "C-c" || k.name === "C-d") {
              return (
                <button
                  key={k.name}
                  type="button"
                  tabIndex={-1}
                  className="kb-drive__key"
                  data-testid={`kb-drive-key-${k.name}`}
                  aria-label={k.aria}
                  {...(k.name === "C-c" ? ctrlC : ctrlD)}
                >
                  {k.label}
                </button>
              );
            }
            if (k.name === "Slash") {
              return (
                <button
                  key={k.name}
                  type="button"
                  tabIndex={-1}
                  className="kb-drive__key"
                  data-testid="kb-drive-key-Slash"
                  aria-label={k.aria}
                  {...slash}
                >
                  {k.label}
                </button>
              );
            }
            return (
              <NoFocusButton
                key={k.name}
                label={k.label}
                aria={k.aria}
                testId={`kb-drive-key-${k.name}`}
                act={() => send(k.name)}
                {...(k.icon ? { icon: k.icon } : {})}
              />
            );
          })}
          {direct ? (
            <>
              <StickyCtrl mods={direct.mods} />
              <NoFocusButton
                label="S-Enter"
                aria="New line without sending"
                testId="kb-drive-key-shift-enter"
                wide
                act={() => sendRaw(direct, SHIFT_ENTER)}
              />
              {NAV_KEY_NAMES.map((n) => (
                <NoFocusButton
                  key={n}
                  label={NAV_LABELS[n].label}
                  aria={NAV_LABELS[n].aria}
                  testId={`kb-drive-key-nav-${n}`}
                  act={() => sendRaw(direct, navKeyBytes(n, direct.appCursor()))}
                />
              ))}
            </>
          ) : null}
          {direct && onLong ? (
            <IconBtn
              tabIndex={-1}
              className="kb-drive__key"
              testId="kb-drive-key-long"
              label="Write a long message"
              icon={<Icon.Pen aria-hidden="true" />}
              {...tap("long", onLong, true)}
            />
          ) : null}
          <span className="kb-drive__replies-host" ref={repliesRef} />
        </div>
        <span className="kb-drive__keysep" aria-hidden="true" />
        {enterKey ? (
          <NoFocusButton
            label={enterKey.label}
            aria={enterKey.aria}
            testId="kb-drive-key-Enter"
            act={enter}
            {...(enterKey.icon ? { icon: enterKey.icon } : {})}
            primary={direct !== null}
          />
        ) : null}
      </div>
    </div>
  );
}
