// T15 - the picture lightbox: a tapped terminal picture, full size.
//
// Esc closes through an explicit keydown handler on the dialog (focus is
// inside it), so it works in every browser. `useCloseRequest` is added for
// Android Back where the CloseWatcher API exists; both paths are
// idempotent. Like the phone's More sheet it owns no history entry. The shared
// focus trap keeps Tab inside and gives the focus back on close. React 18.3 and
// 19 compatible (common APIs only).

import { useCallback, useEffect, useRef, useState, type KeyboardEvent } from "react";
import { Icon } from "@kb/ui/icons";
import { useCloseRequest } from "@kb/ui/useCloseRequest";
import { useFocusTrap } from "../hooks/useFocusTrap";
import type { MediaCache } from "./gfx/media";
import type { OpenPicture } from "./gfx/attach";
import "./gfx/lightbox.css";

export interface LightboxProps {
  picture: OpenPicture | null;
  media: MediaCache;
  onClose: () => void;
}

export function Lightbox({ picture, media, onClose }: LightboxProps) {
  const open = picture !== null;
  const sha = picture?.sha ?? null;
  const dialogRef = useRef<HTMLDivElement | null>(null);
  const closeRef = useRef<HTMLButtonElement | null>(null);
  const [url, setUrl] = useState<string | null>(null);
  const [failed, setFailed] = useState(false);

  const close = useCallback(() => {
    onClose();
  }, [onClose]);
  useCloseRequest(open, close);
  // Before the effect that moves the focus: the trap notes where it was.
  useFocusTrap(dialogRef, open);

  // Focus the dialog and pin the cache entry while open.
  useEffect(() => {
    if (sha === null) return;
    media.pin(sha);
    dialogRef.current?.focus();
    let live = true;
    setUrl(null);
    setFailed(false);
    const known = media.peek(sha);
    if (known !== undefined && known !== "missing") setUrl(known.url);
    else {
      void media.load(sha).then((r) => {
        if (!live) return;
        if (r === "missing") setFailed(true);
        else setUrl(r.url);
      });
    }
    return () => {
      live = false;
      media.unpin(sha);
    };
  }, [sha, media]);

  if (picture === null) return null;

  // No key pressed here reaches what is behind (the panel's F6 would take the focus there). Escape is
  // prevented too: the browser would answer it by closing the next layer, the phone's terminal sheet.
  const onKeyDown = (e: KeyboardEvent<HTMLDivElement>): void => {
    e.stopPropagation();
    if (e.key === "Escape") {
      e.preventDefault();
      close();
    }
  };

  return (
    <div
      ref={dialogRef}
      className="kbgfx-lightbox"
      role="dialog"
      aria-modal="true"
      aria-label="Picture"
      tabIndex={-1}
      data-testid="kb-term-lightbox"
      onKeyDown={onKeyDown}
      onClick={(e) => {
        if (e.target === e.currentTarget) close();
      }}
    >
      {url !== null ? (
        <img className="kbgfx-lightbox__img" src={url} alt={picture.name ?? "Terminal picture"} />
      ) : (
        <span className="kbgfx-lightbox__wait">{failed ? "image unavailable" : "loading"}</span>
      )}
      {picture.name !== undefined ? (
        <span className="kbgfx-lightbox__name" dir="auto">
          {picture.name}
        </span>
      ) : null}
      <button
        ref={closeRef}
        type="button"
        className="kbgfx-lightbox__close"
        aria-label="Close picture"
        onClick={close}
      >
        <Icon.X />
      </button>
    </div>
  );
}
