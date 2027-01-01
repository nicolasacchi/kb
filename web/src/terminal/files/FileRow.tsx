// One file in a list of the panel: a small picture or an icon, its name, one quiet line, and the buttons at the right.
// Its height never changes. The left part is the button that opens it; the focus comes back to that when the file is
// closed (`fileOpen.tsx` finds it by `data-file`).

import { useRef, type ReactElement, type ReactNode } from "react";
import { Icon } from "@kb/ui/icons";
import type { IconName } from "@kb/ui/iconVerbs";
import { NewDot } from "../rail/shared/ListSwitch";
import "../rail/shared/railLists.css";
import type { SeePictures } from "../review/seeApi";
import { displayName } from "./displayName";
import { openKind } from "./fileKinds";
import type { OpenFile } from "./fileOpen";
import { PictureImg, useNear, usePicture } from "./picturePreview";

const iconOf = (file: OpenFile): IconName => {
  if (file.kb !== undefined) return "Doc";
  const kind = file.as ?? openKind(file.name);
  return kind === "picture" ? "ImageFrame" : kind === "page" ? "OpenInReader" : "File";
};

function Small({ file, pictures, icon, on, scroller }: { file: OpenFile; pictures: SeePictures | null; icon?: IconName; on: boolean; scroller?: string }): ReactElement {
  const box = useRef<HTMLSpanElement>(null);
  const near = useNear(box, on, scroller);
  // Named by its address, a picture of a tool has no ending: any name with one makes the hook take it for a picture.
  const look = usePicture({ ...file, name: file.as === "picture" ? "p.png" : file.name }, pictures, on && near);
  const Glyph = Icon[icon ?? iconOf(file)];
  return (
    <span className="kb-rlist__pic" ref={box} aria-hidden="true">
      {typeof look === "object" && look !== null ? <PictureImg look={look} /> : <Glyph />}
    </span>
  );
}

export interface FileRowProps {
  file: OpenFile;
  /** Null: nothing can be loaded, an icon stands for a picture. */
  pictures: SeePictures | null;
  /** The name to show when it is not the file's. */
  name?: string;
  /** The quiet line. */
  sub: ReactNode;
  /** The quiet line says that something is wrong. */
  bad?: boolean;
  isNew?: boolean;
  icon?: IconName;
  /** It is the one that is open beside the list. */
  current?: boolean;
  /** Absent: it cannot be opened now, and the quiet line says why. */
  onOpen?: () => void;
  /** The buttons at the right. */
  children?: ReactNode;
  testId: string;
  state?: string;
  scroller?: string;
}

export function FileRow({ file, pictures, name, sub, bad = false, isNew = false, icon, current = false, onOpen, children, testId, state, scroller }: FileRowProps): ReactElement {
  const shown = displayName(name ?? file.shown ?? file.name);
  return (
    <li className="kb-rlist__row" data-testid={testId} data-state={state}>
      <button type="button" className="kb-rlist__open" data-act="name" data-file={file.href} title={displayName(file.name)} aria-label={`Open ${shown}`} aria-current={current || undefined} disabled={onOpen === undefined} onClick={onOpen}>
        <Small file={file} pictures={pictures} icon={icon} on={onOpen !== undefined} scroller={scroller} />
        <span className="kb-rlist__text">
          <span className="kb-rlist__name">
            {isNew ? <NewDot /> : null}
            {shown}
          </span>
          <span className="kb-rlist__sub" data-tone={bad ? "bad" : undefined}>
            {sub}
          </span>
        </span>
      </button>
      {children}
    </li>
  );
}
