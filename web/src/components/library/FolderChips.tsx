import { useState } from "react";
import { Link } from "react-router-dom";
import { folderWords } from "../../lib/docGroups";
import { galleryUrl } from "../../lib/galleryUrl";
import { MAX_INLINE_CHIPS } from "../../terminal/hub/splitChips";
import { FolderChoice } from "./FilterPanel";
import Panel from "./Panel";

/** A folder to go to; `exact` = only what is directly in it. */
export type FolderPlace = { folder: string; exact: boolean };

// The folders with the newest documents, then "+N": the rest, as the whole tree.
export default function FolderChips({
  places,
  inside,
  total,
  kb,
  phone,
}: {
  places: FolderPlace[];
  /** The open folder these are in; its name is not repeated on every chip. */
  inside?: string | null;
  /** All the folders there are. */
  total: number;
  kb: string;
  phone: boolean;
}) {
  const [open, setOpen] = useState(false);
  const shown = places.slice(0, MAX_INLINE_CHIPS);
  const rest = total - shown.length;
  if (shown.length === 0) return null;
  const name = (folder: string) => folderWords(inside ? folder.slice(inside.length + 1) : folder);
  return (
    <div className="kb-lib__chips" role="group" aria-label={inside ? "Folders in this folder" : "Folders"}>
      {shown.map((p) => (
        <Link key={p.folder} className="kb-lib__chip" to={galleryUrl(kb, { folder: p.folder, folderExact: p.exact })} title={p.folder}>
          {name(p.folder)}
        </Link>
      ))}
      {rest > 0 && (
        <Panel
          id="kb-lib-folders"
          title="Folders"
          open={open}
          onClose={() => setOpen(false)}
          phone={phone}
          trigger={
            <button
              type="button"
              className="kb-lib__chip"
              aria-label={`${rest} more folder${rest === 1 ? "" : "s"}`}
              aria-haspopup="dialog"
              aria-expanded={open}
              onClick={() => setOpen(!open)}
            >
              +{rest}
            </button>
          }
        >
          <FolderChoice onPicked={() => setOpen(false)} />
        </Panel>
      )}
    </div>
  );
}
