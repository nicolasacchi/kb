import { useState, type Ref } from "react";
import type { DocSummary, FolderNode } from "../../api/client";
import { useVisitSince } from "../../hooks/useVisitSince";
import type { DocGroup } from "../../lib/docGroups";
import DocGroups from "./DocGroups";
import DocList, { type DocListHandle } from "./DocList";

// The List view of one corpus: the boxes per folder, or one long list when a part of it was asked for. Keyed on the
// corpus by its caller: when you were here last is kept per corpus.
export default function LibraryRows({
  groups,
  docs,
  folders,
  kb,
  rowHeight,
  phone,
  hasMore,
  loadingMore,
  onMore,
  loose,
  onLoose,
  focusedIndex,
  listRef,
}: {
  groups: DocGroup[] | null;
  docs: DocSummary[];
  folders: FolderNode[];
  kb: string;
  rowHeight: number;
  phone: boolean;
  hasMore: boolean;
  loadingMore: boolean;
  onMore: () => void;
  loose: number;
  onLoose: (n: number) => void;
  focusedIndex: number;
  listRef: Ref<DocListHandle>;
}) {
  const since = useVisitSince(kb);
  const [nowMs] = useState(() => Date.now());
  return groups ? (
    <DocGroups
      groups={groups}
      folders={folders}
      kb={kb}
      since={since}
      nowMs={nowMs}
      rowHeight={rowHeight}
      phone={phone}
      hasMore={hasMore}
      loadingMore={loadingMore}
      onMore={onMore}
      loose={loose}
      onLoose={onLoose}
      focusedIndex={focusedIndex}
    />
  ) : (
    <DocList
      ref={listRef}
      docs={docs}
      kb={kb}
      since={since}
      nowMs={nowMs}
      rowHeight={rowHeight}
      phone={phone}
      onEnd={onMore}
      hasMore={hasMore}
      focusedIndex={focusedIndex}
    />
  );
}
