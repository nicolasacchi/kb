import { useEffect, useMemo, useRef, useState } from "react";
import { Link } from "react-router-dom";
import { Icon } from "@kb/ui/icons";
import type { DocSummary, FolderNode } from "../../api/client";
import { followCursor } from "../../lib/cursorFocus";
import { docKey } from "../../lib/dedupeDocs";
import { folderWords, groupTotal, GROUP_ROWS, type DocGroup } from "../../lib/docGroups";
import { galleryUrl } from "../../lib/galleryUrl";
import DocRow from "./DocRow";

/** The documents in no folder have no address of their own: their box opens in place, this many rows at a time. */
const LOOSE_STEP = 20;

/** The rows the boxes show, in reading order: what the arrow keys walk through. */
export function shownRows(groups: readonly DocGroup[], loose: number): DocSummary[] {
  return groups.flatMap((g) => g.docs.slice(0, g.folder ? GROUP_ROWS : loose));
}

// The opening list: a box per folder with its newest documents, and the way to the whole folder under them.
export default function DocGroups({
  groups,
  folders,
  kb,
  since,
  nowMs,
  rowHeight,
  phone,
  hasMore,
  loadingMore,
  onMore,
  loose,
  onLoose,
  focusedIndex,
}: {
  groups: DocGroup[];
  folders: FolderNode[];
  kb: string;
  since: number | null;
  nowMs: number;
  rowHeight: number;
  phone: boolean;
  hasMore: boolean;
  loadingMore: boolean;
  onMore: () => void;
  /** How many of the documents in no folder are shown. */
  loose: number;
  onLoose: (n: number) => void;
  /** The row the arrow keys are on, counted over all boxes; -1 for none. */
  focusedIndex: number;
}) {
  const list = useRef<HTMLDivElement>(null);
  useEffect(() => {
    followCursor(list.current);
  }, [focusedIndex]);
  const starts = useMemo(() => {
    let at = 0;
    return groups.map((g) => {
      const start = at;
      at += Math.min(g.docs.length, g.folder ? GROUP_ROWS : loose);
      return start;
    });
  }, [groups, loose]);

  return (
    <div className="kb-lib__groups" ref={list} data-testid="library-groups">
      {groups.map((g, i) => {
        const rows = g.docs.slice(0, g.folder ? GROUP_ROWS : loose);
        const total = groupTotal(g, folders, hasMore);
        const name = g.folder ? folderWords(g.folder) : "Not in a folder";
        const href = galleryUrl(kb, { folder: g.folder, folderExact: g.exact });
        const left = g.docs.length - rows.length;
        return (
          <section key={g.folder || "/"} className="kb-lib__group" aria-label={name} data-folder={g.folder}>
            <h2 className="kb-lib__group-name">
              <Icon.Folder aria-hidden />
              {g.folder ? (
                <Link to={href} title={g.folder}>
                  {name}
                </Link>
              ) : (
                name
              )}
            </h2>
            <div className="kb-lib__rows" role="list">
              {rows.map((d, r) => {
                const index = starts[i] + r;
                const at = index === focusedIndex;
                return (
                  <div
                    key={docKey(kb, d.id)}
                    className="kb-lib__item"
                    role="listitem"
                    data-kb-index={index}
                    data-kb-cursor={at ? "true" : undefined}
                  >
                    <DocRow
                      doc={d}
                      kb={kb}
                      since={since}
                      nowMs={nowMs}
                      height={rowHeight}
                      phone={phone}
                      tabStop={index === Math.max(focusedIndex, 0)}
                    />
                  </div>
                );
              })}
            </div>
            {g.folder
              ? (total === null || total > rows.length) && (
                  <Link className="kb-lib__all" to={href}>
                    {total === null ? "All in this folder" : `All ${total.toLocaleString()} in this folder`}
                  </Link>
                )
              : left > 0 && (
                  <button type="button" className="kb-lib__all" onClick={() => onLoose(rows.length + LOOSE_STEP)}>
                    Show {Math.min(left, LOOSE_STEP)} more
                  </button>
                )}
          </section>
        );
      })}
      {hasMore && (
        <button type="button" className="kb-lib__older" onClick={onMore} disabled={loadingMore}>
          {loadingMore ? "Loading…" : "Show older documents"}
        </button>
      )}
    </div>
  );
}

const looseKey = (kb: string | null) => `kb:library:loose:${kb ?? ""}`;

function rememberedLoose(kb: string | null): number {
  try {
    return Math.max(GROUP_ROWS, Number.parseInt(sessionStorage.getItem(looseKey(kb)) ?? "", 10) || 0);
  } catch {
    return GROUP_ROWS;
  }
}

/** How many loose rows are shown, per corpus. Kept for the tab, so Back from a document finds the row it was opened from. */
export function useLooseRows(kb: string | null): [number, (n: number) => void] {
  const [state, setState] = useState(() => ({ kb, n: rememberedLoose(kb) }));
  const now = state.kb === kb ? state : { kb, n: rememberedLoose(kb) };
  if (now !== state) setState(now);
  const show = (n: number) => {
    setState({ kb, n });
    try {
      sessionStorage.setItem(looseKey(kb), String(n));
    } catch {
      /* storage unavailable: it opens closed next time */
    }
  };
  return [now.n, show];
}
