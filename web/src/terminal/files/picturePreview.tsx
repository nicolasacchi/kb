// The previews of the Files tab, of "Just attached" and of the phone's dock. The bytes come only through a script's own
// request with the intent header (`MediaCache`): the doors answer an attachment, and an `<img>` at one is refused. A
// picture is asked for once its preview is near the visible part, and what is held of it goes with the part that shows it.

import { useEffect, useRef, useState, type ReactElement, type RefObject } from "react";
import type { MediaCacheOptions, MediaResult } from "../gfx/media";
import { makePictures, type SeePictures } from "../review/seeApi";
import { displayName } from "./displayName";
import { openKind } from "./fileKinds";

/** A larger attached picture is loaded only when it is opened. A photo of a phone is often between 3 and 10 MiB. */
export const ATTACHED_PICTURE_MAX = 12 * 1024 * 1024;

/** A cache for one part of the page. Null until the first draw is over. */
export function usePictures(mediaOptions?: MediaCacheOptions): SeePictures | null {
  const [pictures, setPictures] = useState<SeePictures | null>(null);
  const options = useRef(mediaOptions);
  useEffect(() => {
    const p = makePictures(options.current, ATTACHED_PICTURE_MAX);
    setPictures(p);
    return () => {
      p.media.dispose();
      setPictures(null);
    };
  }, []);
  return pictures;
}

/** True once `box` is within a screen of the visible part of the panel; at once where a browser cannot say. */
export function useNear(box: RefObject<HTMLElement | null>, on: boolean): boolean {
  const [near, setNear] = useState(() => typeof IntersectionObserver === "undefined");
  useEffect(() => {
    const el = box.current;
    if (el === null || near || !on) return;
    const io = new IntersectionObserver(
      (entries) => {
        if (entries.some((e) => e.isIntersecting)) setNear(true);
      },
      // The box that scrolls is the root: a margin counts only there.
      { root: el.closest(".kb-termshell__panel"), rootMargin: "100% 0px" },
    );
    io.observe(el);
    return () => io.disconnect();
  }, [box, near, on]);
  return near;
}

/** "wait": on its way. "missing": it cannot be drawn. "large": over ATTACHED_PICTURE_MAX, it is loaded only when it is opened. */
export type PictureLook = "wait" | "missing" | "large" | { readonly url: string };

export const PICTURE_NOTE = {
  missing: "This picture cannot be shown here.",
  large: "This picture is too large for a preview.",
} as const;

/** The line that stands for a picture that is not drawn; null while there is one, or it is on its way. */
export const pictureNote = (look: PictureLook): string | null => (look === "missing" || look === "large" ? PICTURE_NOTE[look] : null);

/** The picture of a file, loaded while `on`. Null for a file that is none. */
export function usePicture(file: { name: string; bytes: number; href: string }, pictures: SeePictures | null, on = true): PictureLook | null {
  const [got, setGot] = useState<{ from: SeePictures; href: string; result: MediaResult } | null>(null);
  const { href } = file;
  const picture = openKind(file.name) === "picture";
  const large = file.bytes > ATTACHED_PICTURE_MAX;
  const wanted = on && picture && !large;
  useEffect(() => {
    if (!wanted || pictures === null) return;
    const { media } = pictures;
    let here = true;
    const set = (result: MediaResult): void => {
      if (here) setGot({ from: pictures, href, result });
    };
    // Held while it is on the page: a large one that is opened does not push it out.
    media.pin(href);
    media.load(href).then(set, () => set("missing"));
    return () => {
      here = false;
      media.unpin(href);
    };
  }, [wanted, pictures, href]);
  if (!picture) return null;
  if (large) return "large";
  if (got === null || got.from !== pictures || got.href !== href) return "wait";
  return got.result === "missing" ? "missing" : { url: got.result.url };
}

/** The picture itself. Its name stands beside it. */
export function PictureImg({ look }: { look: PictureLook }): ReactElement | null {
  return typeof look === "object" ? <img src={look.url} alt="" decoding="async" draggable={false} /> : null;
}

/** A small picture beside a row. */
export function Thumb({ look }: { look: PictureLook }): ReactElement {
  return (
    <span className="kb-filesrail__thumb" aria-hidden="true">
      <PictureImg look={look} />
    </span>
  );
}

/** The whole picture across a row, in a box that has its height from the start. A press opens it large. */
export function Preview({ look, name, onOpen }: { look: PictureLook; name: string; onOpen: () => void }): ReactElement {
  if (typeof look === "object") {
    return (
      <button type="button" className="kb-filesrail__preview" data-act="preview" aria-label={`Large view of ${displayName(name)}`} onClick={onOpen}>
        <PictureImg look={look} />
      </button>
    );
  }
  return <div className="kb-filesrail__preview">{pictureNote(look)}</div>;
}
