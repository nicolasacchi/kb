// The Files tab of the terminal's right panel (and of the phone's sheet: the same component). Two questions, one list
// each: "For you" is what the agent made to be looked at, "You sent" is what he gave this terminal. What the agent
// changed in the project stands in Changes, and every file of the project behind the one line at the foot.
//
// A shell has no agent, so there is no switch: the tab is "You sent". Which list is open is what he left, for each
// terminal; news changes the number on the switch, never the list. A drop, a paste on the tab and "Show in Files"
// open "You sent".
//
// File names, paths and server messages are DATA: every one renders as a React text node through `displayName`, never
// as HTML and never as an href. Nothing is read from terminal bytes. No xterm import.

import { useCallback, useEffect, useState, type ClipboardEvent, type DragEvent, type ReactElement } from "react";
import { toast } from "../../lib/toast";
import { namePasted } from "../attach/attach";
import { takeDropped } from "../attach/useFileDrop";
import { useDraft } from "../drafts";
import type { MediaCacheOptions } from "../gfx/media";
import { hasNoConversation } from "../harnessCaps";
import { useTermRail } from "../rail/context";
import { ListFoot, ListSwitch, ListTab, SwitchedList, type ListChoice } from "../rail/shared/ListSwitch";
import { listLeft, markSeen, rememberList, useNewRows } from "../rail/shared/seenRows";
import type { Adding } from "./AddMenu";
import { ForYou } from "./ForYou";
import { FromKb } from "./FromKb";
import { dismissJustAttached, useWantAttached } from "./justAttachedStore";
import { ProjectFiles } from "./ProjectFiles";
import { RailClock } from "./railShared";
import { FOR_YOU, FOR_YOU_READ, rowKey, rowTime, useForYou } from "./useForYou";
import { useRailUpload } from "./useRailUpload";
import { ENDED_ADD, useRunning } from "./useRunning";
import { useSent, YouSent } from "./YouSent";
import "./filesRail.css";

const TAB = "files";
type List = "foryou" | "sent";
const isList = (v: string | null): v is List => v === "foryou" || v === "sent";

const hasFiles = (e: DragEvent): boolean => Array.from(e.dataTransfer?.types ?? []).includes("Files");

export function FilesRail({ mediaOptions }: { mediaOptions?: MediaCacheOptions } = {}): ReactElement {
  const { termId } = useTermRail();
  // What he has open and what he has seen belong to one terminal.
  return <Tab key={termId} mediaOptions={mediaOptions} />;
}

function Tab({ mediaOptions }: { mediaOptions?: MediaCacheOptions }): ReactElement {
  const { termId, sid, harness } = useTermRail();
  const { running } = useRunning(termId);
  // Settled when the tab opens: a shell that gets a session has the switch the next time.
  const [agent] = useState(() => sid !== undefined || !hasNoConversation(harness));
  const list = useForYou(agent ? "whole" : "end");
  const sent = useSent(termId, running);
  const upload = useRailUpload();
  const [, setText] = useDraft(termId, "file-text");
  const [adding, setAdding] = useState<Adding>(null);
  const [layer, setLayer] = useState<"project" | "kb" | null>(null);

  // The tab was opened: the picture is in its list. One that is uploaded while it is open has its card again.
  useEffect(() => dismissJustAttached(termId), [termId]);

  const [open, setOpen] = useState<List | null>(() => {
    const left = listLeft(TAB, termId);
    return isList(left) ? left : null;
  });
  const choose = useCallback(
    (next: List): void => {
      setOpen(next);
      rememberList(TAB, termId, next);
    },
    [termId],
  );
  // The first time: "For you" when it has something, else "You sent". It is decided once.
  const mine = list.rows;
  useEffect(() => {
    if (open === null && mine !== undefined) setOpen(mine.length > 0 ? "foryou" : "sent");
  }, [open, mine]);
  const want = useWantAttached(termId);
  useEffect(() => {
    if (want !== null) choose("sent");
  }, [want, choose]);

  const active: List = agent ? (open ?? "foryou") : "sent";
  const rows = useNewRows({ topic: FOR_YOU, termId, rows: mine, keyOf: rowKey, atOf: rowTime, shown: agent && open === "foryou" });
  const readUpTo = rows.looked ? list.savedAt : 0;
  useEffect(() => {
    if (readUpTo > 0) markSeen(FOR_YOU_READ, termId, readUpTo);
  }, [readUpTo, termId]);

  const [over, setOver] = useState(false);
  const take = (files: File[]): void => {
    if (files.length === 0) return;
    choose("sent");
    setAdding(null);
    void upload(files);
  };
  const refused = (): boolean => {
    if (!running) toast.err(ENDED_ADD);
    return !running;
  };
  const onDrop = (e: DragEvent): void => {
    if (!hasFiles(e)) return;
    e.preventDefault();
    setOver(false);
    if (!refused()) take(takeDropped(e.dataTransfer));
  };
  const onPaste = (e: ClipboardEvent): void => {
    const at = e.target;
    if (at instanceof HTMLElement && at.closest("input, textarea, dialog, [contenteditable]") !== null) return;
    const files = Array.from(e.clipboardData.files);
    const text = e.clipboardData.getData("text/plain");
    if (files.length === 0 && text.trim() === "") return;
    e.preventDefault();
    e.stopPropagation();
    if (refused()) return;
    if (files.length > 0) take(namePasted(files));
    else {
      // Nothing is sent: he reads it first. What waits in the form already stays above it.
      choose("sent");
      setText((now) => (now.trim() === "" ? text : `${now}\n${text}`));
      setAdding("text");
    }
  };

  const choices: ListChoice<List>[] = [
    { id: "foryou", label: "For you", fresh: rows.fresh },
    { id: "sent", label: "You sent", total: sent.total },
  ];
  const youSent = <YouSent termId={termId} running={running} sent={sent} adding={adding} setAdding={setAdding} onFromKb={() => setLayer("kb")} mediaOptions={mediaOptions} />;
  return (
    <ListTab
      className="kb-filesrail"
      data-testid="files-rail"
      data-dragover={over ? "1" : "0"}
      onDragOver={(e) => {
        if (!hasFiles(e)) return;
        e.preventDefault();
        setOver(true);
      }}
      onDragLeave={(e) => {
        if (!(e.relatedTarget instanceof Node) || !e.currentTarget.contains(e.relatedTarget)) setOver(false);
      }}
      onDrop={onDrop}
      onPaste={onPaste}
    >
      <RailClock>
        {agent ? (
          <>
            <ListSwitch choices={choices} active={active} onChoose={choose} idBase="files" label="Files" />
            <SwitchedList idBase="files" active={active}>
              {active === "foryou" ? <ForYou list={list} shown={rows} running={running} mediaOptions={mediaOptions} /> : youSent}
            </SwitchedList>
          </>
        ) : (
          youSent
        )}
      </RailClock>
      <ListFoot>
        <button type="button" data-testid="files-all" disabled={!running} title={running ? undefined : "Can be opened after Resume"} onClick={() => setLayer("project")}>
          All files of the project
        </button>
      </ListFoot>
      {layer === "project" ? <ProjectFiles onClose={() => setLayer(null)} mediaOptions={mediaOptions} /> : null}
      {layer === "kb" ? <FromKb onClose={() => setLayer(null)} onDone={() => setLayer(null)} mediaOptions={mediaOptions} /> : null}
    </ListTab>
  );
}
