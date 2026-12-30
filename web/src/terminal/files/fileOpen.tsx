// Open a file of the Files tab where one stands: a picture in the terminal's picture layer, a text in the layer of the
// To review page, anything else as a download. The bytes come only through a script's own request with the intent
// header (`MediaCache`, `readText`): the doors answer an attachment, and a plain link to them is refused.

import { lazy, Suspense, useCallback, useEffect, useRef, useState, type ReactElement } from "react";
import type { OpenPicture } from "../gfx/attach";
import type { MediaCacheOptions, MediaResult } from "../gfx/media";
import { Lightbox } from "../Lightbox";
import { useTermRail } from "../rail/context";
import { makePictures, PICTURE_MAX, type SeePictures } from "../review/seeApi";
import type { SeePaper } from "../review/toSeeModel";
import { displayName } from "./displayName";
import { endingOf, openKind } from "./fileKinds";

const FileLayer = lazy(() => import("./FileLayer"));

export interface OpenFile {
  name: string;
  /** The name to show in the layers, when the whole one says more than a person needs. */
  shown?: string;
  bytes: number;
  /** The door it is read from (`fileHref`, `keptHref`). */
  href: string;
  /** What is behind the door never changes. Without it a picture is read again each time it is opened, as a text is. */
  fixed?: boolean;
  /** Download it; says itself what went wrong. */
  save: () => Promise<void>;
}

interface Paper {
  file: OpenFile;
  paper: SeePaper;
  plain: boolean;
}

export interface FileOpener {
  open: (file: OpenFile) => void;
  /** Null until the first draw is over. */
  pictures: SeePictures | null;
  /** The layers; the caller draws them once. */
  layer: ReactElement;
}

/** One for each section: what it holds of pictures goes with the section. */
export function useFileOpen(mediaOptions?: MediaCacheOptions): FileOpener {
  const { termId, onPasted } = useTermRail();
  const [pictures, setPictures] = useState<SeePictures | null>(null);
  const [picture, setPicture] = useState<OpenPicture | null>(null);
  const [paper, setPaper] = useState<Paper | null>(null);
  const [saving, setSaving] = useState(false);
  const options = useRef(mediaOptions);
  const opened = useRef(0);
  useEffect(() => {
    const p = makePictures(options.current);
    setPictures(p);
    return () => {
      p.media.dispose();
      setPictures(null);
    };
  }, []);

  const open = useCallback(
    (file: OpenFile): void => {
      const kind = openKind(file.name);
      if (kind === "save") {
        void file.save();
        return;
      }
      if (kind === "picture") {
        // The cache holds a picture by its key. The part after "#" is not sent.
        const key = file.fixed === true ? file.href : `${file.href}#${(opened.current += 1)}`;
        pictures?.open(key);
        setPicture({ id: 0, sha: key, mime: "", w: 0, h: 0, name: displayName(file.shown ?? file.name) });
        return;
      }
      setPaper({
        file,
        plain: kind === "plain",
        paper: { key: file.href, name: file.shown ?? file.name, at: 0, kind: kind === "page" ? "page" : "document", path: file.name, ext: endingOf(file.name), bytes: file.bytes },
      });
    },
    [pictures],
  );
  const closePicture = useCallback(() => setPicture(null), []);
  const closePaper = useCallback(() => setPaper(null), []);
  const save = async (file: OpenFile): Promise<void> => {
    setSaving(true);
    try {
      await file.save();
    } finally {
      setSaving(false);
    }
  };

  const layer = (
    <>
      {paper !== null ? (
        <Suspense fallback={null}>
          <FileLayer
            termId={termId}
            file={paper.paper}
            href={paper.file.href}
            plain={paper.plain}
            // Only the phone's shell gives this.
            phone={onPasted !== undefined}
            saving={saving}
            onSave={() => void save(paper.file)}
            onClose={closePaper}
          />
        </Suspense>
      ) : null}
      {pictures !== null ? <Lightbox picture={picture} media={pictures.media} onClose={closePicture} /> : null}
    </>
  );
  return { open, pictures, layer };
}

/** The name of a file as the button that opens it. `label` is the name shown when the whole one is longer. */
export function FileName({ file, label = file.name, open }: { file: OpenFile; label?: string; open: (file: OpenFile) => void }): ReactElement {
  const shown = displayName(label);
  return (
    <button type="button" className="kb-filesrail__link" data-act="name" title={displayName(file.name)} aria-label={`${openKind(file.name) === "save" ? "Download" : "Open"} ${shown}`} onClick={() => open(file)}>
      {shown}
    </button>
  );
}

/** A small picture beside a row; nothing where it cannot be drawn. */
export function Thumb({ file, pictures }: { file: OpenFile; pictures: SeePictures | null }): ReactElement | null {
  const [got, setGot] = useState<MediaResult | undefined>(undefined);
  const { href } = file;
  const wanted = openKind(file.name) === "picture" && file.bytes <= PICTURE_MAX;
  useEffect(() => {
    if (!wanted || pictures === null) return;
    let on = true;
    void pictures.media.load(href).then((r) => {
      if (on) setGot(r);
    });
    return () => {
      on = false;
    };
  }, [wanted, pictures, href]);
  if (!wanted) return null;
  return (
    <span className="kb-filesrail__thumb" aria-hidden="true">
      {got !== undefined && got !== "missing" ? <img src={got.url} alt="" decoding="async" draggable={false} onError={() => setGot("missing")} /> : null}
    </span>
  );
}
