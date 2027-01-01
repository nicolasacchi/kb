// The Knowledge tab of the terminal's right panel (and of the phone's sheet: the same component). Two questions, one
// list each: "Given" is what kb sent to the agent, "Saved" is what the agent of this session wrote. Over them one
// field that finds a memory or adds one. A row is read first and judged after (`Verdict.tsx`).
//
// A shell has no agent, so it has the field alone. Which list is open is what he left, for each terminal; news changes
// the number on "Saved", never the list. What kb gave never calls him.
//
// While the field, the form or "Set aside" is in front, what is behind stays mounted and hidden: it comes back as it
// was. All text is memory text: React text nodes, never HTML. Nothing is read from terminal bytes. No xterm import.

import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState, type MouseEvent, type ReactElement } from "react";
import type { SessionRecallHit } from "../../../api/generated/SessionRecallHit";
import type { SessionMemoryHit } from "../../../api/generated/SessionMemoryHit";
import { useKbs } from "../../../hooks/useKbs";
import { useNowTick } from "../../../hooks/useNowTick";
import { projectName } from "../../../lib/memoryWords";
import { PresumedCaption } from "../../BindingChip";
import { draftNow, useDraft } from "../../drafts";
import { useRunning } from "../../files/useRunning";
import { hasNoConversation } from "../../harnessCaps";
import { useTermProject } from "../../useTermProject";
import { useTermRail } from "../context";
import { ListFoot, ListSwitch, ListTab, NewLine, SwitchedList, type ListChoice } from "../shared/ListSwitch";
import { listLeft, rememberList, useNewRows, type NewRows } from "../shared/seenRows";
import { ShortList } from "../shared/ShortList";
import { DeskProvider, useNewDesk } from "./desk";
import { FindField, Found, queryOf } from "./FindOrAdd";
import { givenGroups, givenSince } from "./givenGroups";
import { agoText, fromRecall, fromSaved, memKey, sessionHref, type Memory } from "./knowledgeRows";
import { cwdSlug, projectCorpus, resolveRememberTarget } from "./knowledgeWrite";
import { MemoryForm, NEW_TEXT, type Fix } from "./MemoryForm";
import { MemoryItem } from "./MemoryItem";
import { SetAside } from "./SetAside";
import { useAsideCount, useKnowledgeRecalls } from "./useKnowledge";
import { SAVED, savedTime, useSaved } from "./useSaved";
import "./knowledge.css";

const TAB = "knowledge";
type List = "given" | "saved";
/** What stands in front of the lists. */
type Front = { kind: "new"; /** It was there when the tab opened: he did not ask for it now. */ stood?: boolean } | { kind: "fix"; fix: Fix } | { kind: "aside" } | null;

const DEBOUNCE_MS = 250;
const NO_ROWS: readonly SessionRecallHit[] = [];

export function KnowledgeRail(): ReactElement {
  const { termId } = useTermRail();
  // What he has open and what he wrote belong to one terminal.
  return <Tab key={termId} />;
}

/** The box that scrolls the tab: the panel's body, or the phone's sheet. */
function scrollerOf(el: HTMLElement | null): HTMLElement | null {
  for (let up = el?.parentElement ?? null; up !== null; up = up.parentElement) {
    if (/auto|scroll/.test(getComputedStyle(up).overflowY)) return up;
  }
  return null;
}

/**
 * The second press of a double click on ANOTHER button than the first does nothing: a row changes under the pointer,
 * and what was "Useful" a moment ago is "Undo" now.
 */
function useNoDoubleClick(): (e: MouseEvent) => void {
  const last = useRef("");
  return (e) => {
    const button = e.target instanceof Element ? e.target.closest("button, a") : null;
    const name = button === null ? "" : `${button.getAttribute("data-act") ?? button.textContent} ${button.closest("[data-key]")?.getAttribute("data-key") ?? ""}`;
    if (e.detail > 1 && name !== last.current) {
      e.preventDefault();
      e.stopPropagation();
      return;
    }
    last.current = name;
  };
}

function Tab(): ReactElement {
  const { termId, sid, harness, presumed = false, cwd } = useTermRail();
  const { running } = useRunning(termId);
  const tp = useTermProject();
  const kbsQ = useKbs();
  const kbs = Array.isArray(kbsQ.data) ? kbsQ.data : null;
  const nowMs = useNowTick();
  // Settled when the tab opens: a shell that gets a session has its lists the next time.
  const [agent] = useState(() => sid !== undefined || !hasNoConversation(harness));
  // Never the folder's name while the session is asked: a press would be kept under a name no agent asks with.
  const project = cwdSlug(tp.project ?? (tp.loading ? undefined : cwd)) || null;
  const known = project !== null || !tp.loading;
  const mine = useMemo(() => {
    if (project === null) return [];
    const corpus = kbs === null ? undefined : projectCorpus(kbs, project);
    return corpus === undefined ? [project] : [project, projectName(corpus)];
  }, [project, kbs]);

  const recalls = useKnowledgeRecalls(agent ? sid : undefined);
  const given = recalls.data?.kind === "ok" && Array.isArray(recalls.data.data.recalls) ? recalls.data.data.recalls : NO_ROWS;
  const saved = useSaved(agent ? sid : undefined);
  const ofSession = useMemo(() => new Set((saved.rows ?? []).map(memKey)), [saved.rows]);
  // What a guessed session wrote may be somebody else's: no Undo takes it back.
  const wrote = useMemo(() => (presumed ? new Set<string>() : ofSession), [presumed, ofSession]);
  const read = useMemo(() => new Set([...ofSession, ...given.map(memKey)]), [ofSession, given]);

  // ---- what is in front ----
  const box = useRef<HTMLDivElement>(null);
  const [front, setFront] = useState<Front>(() => (draftNow(termId, NEW_TEXT) === "" ? null : { kind: "new", stood: true }));
  const depth = useRef(0);
  /** Where the keyboard goes when the lists are back: a row, a button, or the field. */
  const back = useRef<{ key?: string; act: string } | null>(null);
  const overAside = useRef(false);
  const shownFront = useRef(front);
  useEffect(() => {
    shownFront.current = front;
  });
  const bring = useCallback((next: Front): void => {
    overAside.current = shownFront.current?.kind === "aside";
    if (!overAside.current) depth.current = scrollerOf(box.current)?.scrollTop ?? 0;
    setFront(next);
  }, []);
  const leave = (to: { key?: string; act: string }): void => {
    // A correction that was begun in "Set aside" goes back there.
    if (overAside.current) {
      overAside.current = false;
      setFront({ kind: "aside" });
      return;
    }
    back.current = to;
    setFront(null);
  };
  const field = useRef<HTMLInputElement>(null);
  const toField = useCallback((): void => field.current?.focus({ preventScroll: true }), []);
  useLayoutEffect(() => {
    const scroller = scrollerOf(box.current);
    if (front !== null) {
      if (front.kind === "aside") {
        if (scroller) scroller.scrollTop = 0;
        box.current?.querySelector<HTMLElement>('[data-act="back"]')?.focus({ preventScroll: true });
      }
      return;
    }
    const to = back.current;
    if (to === null) return;
    back.current = null;
    if (scroller) scroller.scrollTop = depth.current;
    const row = to.key === undefined ? box.current : [...(box.current?.querySelectorAll("[data-key]") ?? [])].find((el) => el.getAttribute("data-key") === to.key && el.closest("[hidden]") === null);
    const at = row?.querySelector<HTMLElement>(`[data-act="${to.act}"]`) ?? field.current;
    at?.focus({ preventScroll: true });
    at?.scrollIntoView?.({ block: "nearest" });
  }, [front]);

  // ---- the field ----
  const [text, setText] = useDraft(termId, "memory-search");
  const [q, setQ] = useState(() => queryOf(text));
  const [every, setEvery] = useState(false);
  useEffect(() => {
    const t = window.setTimeout(() => setQ(queryOf(text)), queryOf(text) === "" ? 0 : DEBOUNCE_MS);
    return () => window.clearTimeout(t);
  }, [text]);
  const clear = (): void => {
    setText("");
    setQ("");
    setEvery(false);
    toField();
  };
  const finding = q !== "";

  const [spoken, say] = useState("");
  const openForm = useCallback((fix: Fix): void => bring({ kind: "fix", fix }), [bring]);
  const desk = useNewDesk(
    useMemo(
      () => ({ termId, harness, sid: presumed ? undefined : sid, agent, running, project, mine, read, wrote, nowMs, openForm, say, toField }),
      [termId, harness, presumed, sid, agent, running, project, mine, read, wrote, nowMs, openForm, toField],
    ),
  );

  // ---- the lists ----
  const [open, setOpen] = useState<List>(() => (listLeft(TAB, termId) === "saved" ? "saved" : "given"));
  const choose = useCallback(
    (next: List): void => {
      setOpen(next);
      rememberList(TAB, termId, next);
    },
    [termId],
  );
  // A list behind the field was not on the page yet: nothing of it was seen.
  const [bare, setBare] = useState(!finding && front === null);
  useEffect(() => {
    if (!finding && front === null) setBare(true);
  }, [finding, front]);
  const kept = useMemo(() => saved.rows?.filter((r) => !desk.takenBack.has(memKey(r))), [saved.rows, desk.takenBack]);
  const savedRows = useNewRows({ topic: SAVED, termId, rows: kept, keyOf: memKey, atOf: savedTime, shown: agent && open === "saved" && bare });
  const choices: ListChoice<List>[] = [
    { id: "given", label: "Given" },
    { id: "saved", label: "Saved", fresh: savedRows.fresh },
  ];

  const aside = useAsideCount(project, known).data ?? 0;
  const target = kbsQ.isPending || !known ? null : kbs === null ? "failed" : resolveRememberTarget(kbs, project ?? undefined);
  /** What was in the field when each memory was saved: it stands on top of that search, and of no other. */
  const [savedFor, setSavedFor] = useState<Readonly<Record<string, string>>>({});
  const onSaved = (m: Memory): void => {
    if (front?.kind === "new") {
      // The new one stands on top of what is found, so something has to be searched.
      let words = text;
      if (queryOf(text) === "") {
        words = (m.found?.sentence ?? m.title ?? "").slice(0, 80);
        setText(words);
      }
      setQ(queryOf(words));
      setSavedFor((all) => ({ ...all, [memKey(m)]: queryOf(words) }));
    }
    leave({ key: memKey(m), act: "open" });
  };
  const noDouble = useNoDoubleClick();
  const top = useMemo(() => desk.added.filter((m) => savedFor[memKey(m)] === q), [desk.added, savedFor, q]);

  return (
    <ListTab ref={box} className="kb-know" data-testid="knowledge-rail" onClickCapture={noDouble}>
      <DeskProvider value={desk}>
        <p className="kb-know__said" role="status">
          {spoken}
        </p>
        <div className="kb-know__behind" hidden={front !== null}>
          {presumed ? <PresumedCaption className="kb-know__note" /> : null}
          <FindField text={text} onText={setText} onClear={clear} input={field} />
          {finding ? (
            <Found
              q={q}
              every={every}
              ready={known}
              top={top}
              onEvery={() => {
                setEvery(true);
                toField();
              }}
              onSave={() => bring({ kind: "new" })}
            />
          ) : null}
          {agent ? (
            <div className="kb-know__behind" hidden={finding}>
              <ListSwitch choices={choices} active={open} onChoose={choose} idBase="knowledge" label="Memories" />
              <SwitchedList idBase="knowledge" active={open}>
                {sid === undefined ? (
                  <p className="kb-rlist__empty">Nothing yet.</p>
                ) : open === "given" ? (
                  <Given rows={given} waits={recalls.isPending} failed={recalls.isError && recalls.data === undefined} asOf={recalls.dataUpdatedAt} nowMs={nowMs} onRetry={() => void recalls.refetch()} />
                ) : (
                  <Saved list={savedRows} waits={saved.rows === undefined} failed={saved.failed} asOf={saved.asOf} onRetry={saved.retry} />
                )}
              </SwitchedList>
            </div>
          ) : finding ? null : (
            <p className="kb-rlist__empty">Find what kb knows{project === null ? "" : ` about ${project}`}.</p>
          )}
        </div>
        {front?.kind === "aside" ? <SetAside onBack={() => leave({ act: "aside" })} /> : null}
        {front?.kind === "new" || front?.kind === "fix" ? (
          <MemoryForm
            fix={front.kind === "fix" ? front.fix : undefined}
            start={text.trim()}
            takesFocus={front.kind === "fix" || front.stood !== true}
            target={target}
            onRetry={() => void kbsQ.refetch()}
            onSaved={onSaved}
            onCancel={() => leave(front.kind === "fix" ? { key: memKey(front.fix.old), act: "open" } : { act: "field" })}
          />
        ) : null}
      </DeskProvider>
      {(aside > 0 && front === null) || (agent && sid !== undefined) ? (
        <ListFoot>
          {aside > 0 && front === null ? (
            <button type="button" data-act="aside" onClick={() => bring({ kind: "aside" })}>
              Set aside {aside}
            </button>
          ) : null}
          {agent && sid !== undefined ? (
            <a href={sessionHref(sid)} target="_blank" rel="noreferrer" data-testid="kn-session">
              Session page
            </a>
          ) : null}
        </ListFoot>
      ) : null}
    </ListTab>
  );
}

function Failed({ onRetry }: { onRetry: () => void }): ReactElement {
  return (
    <p className="kb-know__line" role="alert">
      <span>Could not read the list.</span>
      <button type="button" className="kb-panel__btn kb-panel__btn--quiet" data-act="again" onClick={onRetry}>
        Try again
      </button>
    </p>
  );
}

/** "14:32" today, "28 Dec, 14:32" before. */
function clock(unix: number, nowMs: number): string {
  const at = new Date(unix * 1000);
  const time = at.toLocaleTimeString("en-GB", { hour: "2-digit", minute: "2-digit" });
  return at.toDateString() === new Date(nowMs).toDateString() ? time : `${at.toLocaleDateString("en-GB", { day: "numeric", month: "short" })}, ${time}`;
}

function Given({ rows, waits, failed, asOf, nowMs, onRetry }: { rows: readonly SessionRecallHit[]; waits: boolean; failed: boolean; asOf: number; nowMs: number; onRetry: () => void }): ReactElement {
  /** What the list was made from: later rows wait behind the heading. */
  const [held, setHeld] = useState<readonly SessionRecallHit[]>(rows);
  const [earlier, setEarlier] = useState(false);
  const shown = held.length > 0 ? held : rows;
  useEffect(() => {
    if (held.length === 0 && rows.length > 0) setHeld(rows);
  }, [held, rows]);
  const groups = useMemo(() => givenGroups(shown), [shown]);
  const now = useMemo(() => new Map(rows.map((r) => [memKey(r), r])), [rows]);
  if (failed) return <Failed onRetry={onRetry} />;
  if (shown.length === 0) return <p className="kb-rlist__empty">{waits ? "Loading" : "kb has given nothing to this agent yet."}</p>;
  // The order is the held one; what a row says is the newest.
  const item = (r: SessionRecallHit): ReactElement => <MemoryItem m={{ ...fromRecall(now.get(memKey(r)) ?? r), used: r.used || now.get(memKey(r))?.used }} asOf={asOf} />;
  const show = (): void => {
    setHeld(rows);
    document.getElementById("knowledge-list-given")?.focus({ preventScroll: true });
  };
  return (
    <>
      <NewLine waiting={givenSince(shown, rows)} onShow={show}>
        <h3 className="kb-know__h" title={groups.at === null ? undefined : agoText(groups.at, nowMs)}>
          Given last{groups.at === null ? null : <>, <time dateTime={new Date(groups.at * 1000).toISOString()}>{clock(groups.at, nowMs)}</time></>}
        </h3>
      </NewLine>
      <ShortList items={groups.last} keyOf={memKey} testId="kn-last">
        {item}
      </ShortList>
      {groups.earlier.length === 0 ? null : (
        <button type="button" className="kb-panel__btn kb-know__earlier" data-act="earlier" aria-expanded={earlier} onClick={() => setEarlier(!earlier)}>
          Earlier in this session: {groups.earlier.length}
        </button>
      )}
      {earlier ? (
        <ShortList items={groups.earlier} keyOf={memKey} testId="kn-earlier">
          {item}
        </ShortList>
      ) : null}
    </>
  );
}

function Saved({ list, waits, failed, asOf, onRetry }: { list: NewRows<SessionMemoryHit>; waits: boolean; failed: boolean; asOf: number; onRetry: () => void }): ReactElement {
  if (failed) return <Failed onRetry={onRetry} />;
  if (list.rows.length === 0) return <p className="kb-rlist__empty">{waits ? "Loading" : "This agent has saved nothing yet."}</p>;
  return (
    <>
      <NewLine waiting={list.waiting} onShow={list.show}>
        <h3 className="kb-know__h">Saved in this session</h3>
      </NewLine>
      <ShortList items={list.rows} keyOf={memKey} testId="kn-saved">
        {(r) => <MemoryItem m={fromSaved(r)} asOf={asOf} isNew={list.isNew(r)} />}
      </ShortList>
    </>
  );
}
