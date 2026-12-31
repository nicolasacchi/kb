// What a session's conversation can link to: the files and commits it touched, the dispatch board, and the code reader
// of its corpus. Used by the Conversation view and by an agent that fills the pane or the phone's screen.

import { useMemo } from "react";
import { useDispatchEnabled } from "../../hooks/useDispatch";
import { useSessionCommits, useSessionFiles } from "../../hooks/useSessionRefs";
import { EMPTY_CTX, type LinkCtx } from "./convLinks";
import { useConvCodeReader } from "./useConvCodeReader";

/** `termId`: the terminal the session runs in. `on`: the lists may be read now. They only decorate text, so what they decorate comes first. */
export function useConvLinkCtx(termId: string, sid: string | undefined, on: boolean): LinkCtx {
  const files = useSessionFiles(sid, on);
  const commits = useSessionCommits(sid, on);
  const dispatchOn = useDispatchEnabled();
  // CONVREADER: the declared repo map + code_url of this session's corpus; no kb-code request.
  const { reader: codeReader, reason: noReaderReason } = useConvCodeReader(sid ?? "", commits.data, on, {
    termId,
    files: files.data,
    filesAt: files.dataUpdatedAt,
  });
  return useMemo<LinkCtx>(() => {
    const f = files.data;
    const c = commits.data;
    // The id kinds (dispatch act, session UUID) need no file or commit list.
    const ids = { ...(sid === undefined ? {} : { sid }), dispatch: { enabled: dispatchOn }, codeReader, noReaderReason };
    if (!f?.length && !c?.length) return { ...EMPTY_CTX, ...ids };
    const fileMap: LinkCtx["files"] = new Map();
    for (const x of f ?? []) fileMap.set(x.path, x);
    const shas = new Set<string>();
    const subjects = new Map<string, string>();
    for (const x of c ?? []) {
      const sha = x.sha_full ?? x.sha;
      if (!sha) continue;
      shas.add(sha);
      if (x.subject) subjects.set(sha, x.subject);
    }
    return { files: fileMap, commits: shas, commitSubjects: subjects, ...ids };
  }, [files.data, commits.data, sid, dispatchOn, codeReader, noReaderReason]);
}
