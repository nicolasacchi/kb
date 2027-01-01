// Open a file of the Files tab where one stands: every file in one layer, the one of the To review page, with the way
// to the file before and after it in the same list. The bytes come only through a script's own request with the intent
// header (`MediaCache`, `readContent`): the doors answer an attachment, and a plain link to them is refused.

import { lazy, Suspense, useCallback, useMemo, useRef, useState, type ReactElement, type ReactNode } from "react";
import { toast } from "../../lib/toast";
import type { MediaCacheOptions } from "../gfx/media";
import { useTermRail } from "../rail/context";
import type { SeePictures } from "../review/seeApi";
import type { SeePaper } from "../review/toSeeModel";
import { displayName } from "./displayName";
import { endingOf, openKind, type OpenKind } from "./fileKinds";
import { downloadFile, fileHref, type FilesRoot } from "./filesApi";
import { KbFrame } from "./KbFrame";
import { usePictures } from "./picturePreview";
import { errText } from "./railShared";

const FileLayer = lazy(() => import("./FileLayer"));

export interface OpenFile {
  name: string;
  /** The name to show in the layer, when the whole one says more than a person needs. */
  shown?: string;
  bytes: number;
  /** The door it is read from (`fileHref`, `keptHref`). */
  href: string;
  /** What is behind the door never changes. Without it a picture is read again each time it is opened, as a text is. */
  fixed?: boolean;
  /** What it is, where its name does not say it. */
  as?: OpenKind;
  /** A document of kb: it is shown as the page it is, not read from `href`. */
  kb?: { readonly kb: string; readonly id: string };
  /** Download it; says itself what went wrong. Absent: there is nothing to download. */
  save?: () => Promise<void>;
  /**
   * What can be done with it beside Download: at most two. One that ends the reading calls `done`: the layer goes,
   * and the prompt is behind it.
   */
  put?: (done: () => void) => ReactNode;
  /** The rest, behind "More". */
  more?: (done: () => void) => ReactNode;
}

/** The row's button that opens the file at `href`: the focus comes back to it. */
export const rowOf = (href: string): HTMLElement | null => [...document.querySelectorAll<HTMLElement>("[data-file]")].find((b) => b.dataset.file === href) ?? null;

/** A file the runner has: below `root`, at `path`. */
export function runnerFile(termId: string, root: FilesRoot, path: string, of: { name: string; bytes: number; shown?: string }): OpenFile {
  const name = of.shown ?? of.name;
  return {
    ...of,
    href: fileHref(termId, root, path),
    save: () => downloadFile(termId, root, path, name, { bytes: of.bytes }).catch((e: unknown) => void toast.err(`${displayName(name)}: ${errText(e, "Could not download the file.")}`)),
  };
}

interface Opened {
  readonly files: readonly OpenFile[];
  readonly at: number;
  /** One more with each file that is opened: a picture is read again. */
  readonly turn: number;
}

export interface FileOpener {
  /** `among`: the list it stands in, for the way to the next one. */
  open: (file: OpenFile, among?: readonly OpenFile[]) => void;
  /** Null until the first draw is over. */
  pictures: SeePictures | null;
  /** The layer; the caller draws it once. */
  layer: ReactElement | null;
  /** The open file's address; null when none is. */
  current: string | null;
  close: () => void;
}

/** One for each list: what it holds of pictures goes with it. `inside`: the file stands beside its list, not over it. `done`: what ends the reading, where closing the file is not enough. */
export function useFileOpen(mediaOptions?: MediaCacheOptions, inside = false, done?: () => void): FileOpener {
  const { termId, onPasted } = useTermRail();
  const pictures = usePictures(mediaOptions);
  const [opened, setOpened] = useState<Opened | null>(null);
  const [saving, setSaving] = useState(false);
  const turns = useRef(0);

  const open = useCallback((file: OpenFile, among: readonly OpenFile[] = [file]): void => {
    const at = among.findIndex((f) => f.href === file.href);
    setOpened({ files: at < 0 ? [file] : among, at: Math.max(at, 0), turn: (turns.current += 1) });
  }, []);
  const go = useCallback((at: number): void => {
    const turn = (turns.current += 1);
    setOpened((was) => (was === null ? null : { ...was, at, turn }));
  }, []);
  const close = useCallback((): void => setOpened(null), []);
  const save = async (file: OpenFile): Promise<void> => {
    setSaving(true);
    try {
      await file.save?.();
    } finally {
      setSaving(false);
    }
  };

  const file = opened?.files[opened.at];
  // What a button of the layer began may be done only when another file is open: that one stays.
  const shown = useRef<string | undefined>(undefined);
  shown.current = file?.href;
  const finish = (href: string): void => {
    if (shown.current === href) (done ?? close)();
  };
  const kind = file === undefined ? "text" : (file.as ?? openKind(file.name));
  // The cache holds a picture by its key. The part after "#" is not sent.
  const id = file === undefined ? "" : file.fixed === true ? file.href : `${file.href}#${opened?.turn ?? 0}`;
  const picture = useMemo(() => {
    if (kind !== "picture" || pictures === null || id === "") return undefined;
    pictures.open(id);
    return { media: pictures.media, id };
  }, [kind, pictures, id]);

  let layer: ReactElement | null = null;
  // A picture waits for the cache, which is there after the first draw.
  if (opened !== null && file !== undefined && (kind !== "picture" || picture !== undefined)) {
    const name = file.shown ?? file.name;
    const paper: SeePaper = { key: file.href, name, at: 0, kind: kind === "page" ? "page" : "document", path: name, ext: endingOf(file.name), bytes: file.bytes > 0 ? file.bytes : null };
    layer = (
      <Suspense fallback={null}>
        <FileLayer
          termId={termId}
          file={paper}
          href={file.href}
          plain={kind === "text"}
          picture={picture}
          frame={file.kb === undefined ? undefined : <KbFrame kb={file.kb.kb} id={file.kb.id} title={displayName(name)} />}
          nav={{ at: opened.at, of: opened.files.length, go }}
          put={file.put?.(() => finish(file.href))}
          more={file.more?.(() => finish(file.href))}
          // Only the phone's shell gives this.
          phone={onPasted !== undefined}
          inside={inside}
          saving={saving}
          onSave={file.save === undefined ? undefined : () => void save(file)}
          onClose={close}
          backTo={() => rowOf(file.href)}
        />
      </Suspense>
    );
  }
  return { open, pictures, layer, current: file?.href ?? null, close };
}
