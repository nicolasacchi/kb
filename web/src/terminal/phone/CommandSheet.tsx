// CMDSHEET - the phone Commands sheet: the effective harness catalogue (shipped
// defaults plus synced edits) one tap from the key bar.
//
// A floating, NON-modal panel anchored above the key bar (like the old slash
// menu it replaces): it overlays, so opening or closing it never resizes the
// Watch pane or the grid. The list is the palette's own `CommandList` (variant
// "sheet"), so there is no second send rule: paste is one paste without Enter,
// text is flattened to one line, an entry with args shows its form first, a run
// entry that the runner refuses toasts and keeps the text, and a typed-command
// guard rides `drive.confirm` inside `sendText`.
//
// It never blurs the input proxy: its own buttons act on pointerdown with
// `preventDefault`, rows already prevent mousedown, and nothing here calls
// `blur()`. The only deliberate focus move is the args form (or the search
// field); after a send from inside the sheet focus goes back to the proxy.
// A command pasted over REST does not feed the direct-typing line mirror
// (`directLine`): that is the accepted lossy convention for pasted entries.
//
// An unsent search and unsent arguments wait in `drafts.ts` while the sheet is closed, per terminal.

import { useRef, type KeyboardEvent } from "react";
import { Icon } from "@kb/ui/icons";
import { CommandList, refocusTermInput as refocusProxy } from "../commands/palette/CommandList";
import { useDraft, useSending } from "../drafts";
import type { Drive } from "./driveApi";
import { useLandscapePhone } from "./useLandscapePhone";
import { usePhoneFind } from "./phoneFind";
import { IconBtn } from "./IconBtn";
import { useTermLayer } from "./useSheetHistory";

export interface CommandSheetProps {
  drive: Drive;
  onClose: () => void;
  /** An entry reached the session (the OSC 52 typing clock). */
  onTyped?: () => void;
}

export function CommandSheet({ drive, onClose, onTyped }: CommandSheetProps) {
  const root = useRef<HTMLDivElement | null>(null);
  // BPHONE: Close, Escape and the platform close request all end here, so the soft keyboard
  // never drops (a no-op without direct typing: there is no proxy element).
  const close = (): void => {
    refocusProxy();
    onClose();
  };
  // Back closes the overlay before it leaves the page.
  useTermLayer(true, close);
  // A landscape phone has no room for the search field next to three rows: it sits behind a toggle.
  const landscape = useLandscapePhone();
  // PHONEMIN: Find in the terminal's buffer (Watch mode only: the context is absent otherwise).
  const find = usePhoneFind();
  const search = useDraft(drive.termId, "command-search");
  const form = useDraft(drive.termId, "command-arguments");
  const sending = useSending(drive.termId, "command");

  const onKeyDown = (e: KeyboardEvent<HTMLDivElement>): void => {
    if (e.key !== "Escape") return;
    e.preventDefault();
    e.stopPropagation();
    close();
  };

  return (
    // eslint-disable-next-line jsx-a11y/no-noninteractive-element-interactions
    <div
      ref={root}
      className="kb-drive__cmdsheet"
      data-testid="kb-drive-cmdsheet"
      role="dialog"
      aria-modal="false"
      aria-label="Commands"
      onKeyDown={onKeyDown}
    >
      <div className="kb-drive__cmdsheet-head">
        <p className="kb-drive__cmdsheet-title">
          <Icon.Commands aria-hidden="true" /> Commands
        </p>
        {find ? (
          <button
            type="button"
            tabIndex={-1}
            className="kb-drive__key"
            data-testid="kb-term-phone-find"
            onPointerDown={(e) => e.preventDefault()}
            onMouseDown={(e) => e.preventDefault()}
            onClick={() => {
              // Opening Find moves focus to its field on purpose: no refocus of the proxy here.
              onClose();
              find.open();
            }}
          >
            Find
          </button>
        ) : null}
        <IconBtn
          tabIndex={-1}
          className="kb-drive__key"
          testId="kb-drive-cmdsheet-close"
          label="Close commands"
          icon={<Icon.X aria-hidden="true" />}
          onPointerDown={(e) => {
            e.preventDefault();
            close();
          }}
          onMouseDown={(e) => e.preventDefault()}
        />
      </div>
      <CommandList
        termId={drive.termId}
        harness={drive.harness}
        viewer={drive.viewer}
        variant="sheet"
        searchToggle={landscape}
        search={search}
        form={form}
        sending={sending}
        onNavigate={onClose}
        onSent={() => {
          onTyped?.();
          // Focus is only ever inside the sheet after the args form or the search field took it.
          const inside = root.current?.contains(document.activeElement) ?? false;
          if (inside) refocusProxy();
          onClose();
        }}
      />
    </div>
  );
}
