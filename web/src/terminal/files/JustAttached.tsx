// "Just attached": the picture that was uploaded, pasted or dropped a moment ago, to see that it is the right one. A
// card at the foot of the right panel, whichever tab is open, and a line of the phone's dock. It goes when it is
// closed, when the Files tab is opened and when the message is sent, never by time. It takes no focus: a press on it
// leaves the keyboard where it is.

import { useRef, type MouseEvent, type PointerEvent, type ReactElement } from "react";
import { Icon } from "@kb/ui/icons";
import { askFocus } from "../focusIntent";
import type { MediaCacheOptions } from "../gfx/media";
import { useTermRail } from "../rail/context";
import { displayName } from "./displayName";
import { fileHref } from "./filesApi";
import { dismissJustAttached, useJustAttached, wantAttached, type JustAttached } from "./justAttachedStore";
import { PictureImg, pictureNote, usePicture, usePictures, type PictureLook } from "./picturePreview";
import "./justAttached.css";

const keepFocus = (e: MouseEvent | PointerEvent): void => e.preventDefault();

function useLook(termId: string, just: JustAttached, mediaOptions?: MediaCacheOptions): PictureLook {
  return usePicture({ name: just.stored, bytes: just.bytes, href: fileHref(termId, "up", just.stored) }, usePictures(mediaOptions)) ?? "missing";
}

function Name({ just }: { just: JustAttached }): ReactElement {
  const name = displayName(just.name);
  return (
    <p className="kb-justpic__what">
      <span className="kb-justpic__name" dir="auto" title={name}>
        {name}
      </span>
      {just.more > 0 ? <span className="kb-justpic__more">+{just.more} more</span> : null}
    </p>
  );
}

function CloseButton({ onClose }: { onClose: () => void }): ReactElement {
  return (
    <button type="button" className="kb-justpic__close" data-testid="just-attached-close" aria-label="Close the preview" title="Close" onPointerDown={keepFocus} onMouseDown={keepFocus} onClick={onClose}>
      <Icon.X aria-hidden="true" />
    </button>
  );
}

function Card({ termId, just, mediaOptions }: { termId: string; just: JustAttached; mediaOptions?: MediaCacheOptions }): ReactElement {
  const { selectTab } = useTermRail();
  const box = useRef<HTMLElement>(null);
  const look = useLook(termId, just, mediaOptions);
  /** The keyboard pressed it: the button goes, so the focus needs a place. */
  const byKeyboard = (): boolean => box.current?.contains(document.activeElement) === true;
  const close = (): void => {
    if (byKeyboard()) askFocus(termId);
    dismissJustAttached(termId);
  };
  const show = (): void => {
    wantAttached(termId, byKeyboard() ? "focus" : "look");
    dismissJustAttached(termId);
    selectTab?.("files");
  };
  return (
    <section className="kb-justpic" aria-label="Just attached" data-testid="just-attached" ref={box}>
      <div className="kb-justpic__head">
        <h3 className="kb-justpic__h">Just attached</h3>
        <CloseButton onClose={close} />
      </div>
      <div className="kb-justpic__pic">{pictureNote(look) ?? <PictureImg look={look} />}</div>
      <Name just={just} />
      <button type="button" className="kb-justpic__show" data-testid="just-attached-show" onPointerDown={keepFocus} onMouseDown={keepFocus} onClick={show}>
        Show in Files
      </button>
    </section>
  );
}

/** The card of the open right panel. */
export function JustAttachedCard({ mediaOptions }: { mediaOptions?: MediaCacheOptions }): ReactElement | null {
  const { termId } = useTermRail();
  const just = useJustAttached(termId);
  return just === null ? null : <Card termId={termId} just={just} mediaOptions={mediaOptions} />;
}

/** The line of the phone's dock, where the upload was shown. */
export function JustAttachedLine({ termId, just, mediaOptions }: { termId: string; just: JustAttached; mediaOptions?: MediaCacheOptions }): ReactElement {
  const look = useLook(termId, just, mediaOptions);
  const note = pictureNote(look);
  return (
    <div className="kb-justpic kb-justpic--line" role="group" aria-label="Just attached" data-testid="just-attached-line">
      {note === null ? (
        <span className="kb-justpic__small" aria-hidden="true">
          <PictureImg look={look} />
        </span>
      ) : null}
      <div className="kb-justpic__words">
        <Name just={just} />
        {note === null ? null : <p className="kb-justpic__note">{note}</p>}
      </div>
      <CloseButton onClose={() => dismissJustAttached(termId)} />
    </div>
  );
}
