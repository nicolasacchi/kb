// KNOW2 - what the rows of the Knowledge tab share: what is open, what he pressed a moment ago, and the writes.
//
// One memory can stand in more than one list, so its state is kept by memory and not by row. It lives as long as the
// tab is on the page; the server has what he said.
//
//   * A press shows at once. Presses on one memory go to the server one after the other, in the order they were made.
//   * One that is refused puts the row back as it was, and the server's words are said.
//   * What the server said last wins: the answer to a press, the open row's own read or the list, by their time.

import { createContext, useCallback, useContext, useEffect, useMemo, useRef, useState } from "react";
import { useQueryClient, type QueryClient } from "@tanstack/react-query";
import type { MemoryRead } from "../../../api/generated/MemoryRead";
import type { MemoryReport } from "../../../api/generated/MemoryReport";
import type { MemoryVerdict } from "../../../api/generated/MemoryVerdict";
import { ApiError, resolveComment, unresolveComment } from "../../../api/client";
import { toast } from "../../../lib/toast";
import { memKey, withVerdict, withoutVerdict, type Memory } from "./knowledgeRows";
import { KnowledgeWriteError } from "./knowledgeWrite";
import { ASIDE_KEY, memoryKey } from "./useKnowledge";
import { rememberOwn } from "./useSaved";
import { isGone, onceIndexed, putVerdict, takeVerdict, undoCorrection, undoSave } from "./verdictApi";

export interface RowState {
  open?: boolean;
  /** The two answers to "Not useful" stand there. */
  asking?: boolean;
  /** Useful was pressed: the line with its Undo stands until the row is closed. */
  just?: boolean;
  /** The reports he closed here, for their Undo. */
  closed?: readonly MemoryReport[];
  /** The request to correct it is on the prompt. */
  asked?: boolean;
  /** It was taken back after that. */
  late?: boolean;
  /** Saved from this tab a moment ago. */
  fresh?: boolean;
  /** His verdicts as of `at` (ms); Infinity while a press is on its way. */
  said?: { verdicts: readonly MemoryVerdict[]; at: number };
}

/** A memory that took the place of another, written from this tab. */
export interface Correction {
  kb: string;
  id: string;
  title: string;
  source_relative?: string;
}

export interface Desk {
  termId: string;
  harness: string;
  /** The session is known for sure; a guessed one is never written anywhere. */
  sid: string | undefined;
  /** False for a shell: nobody reads a request there. */
  agent: boolean;
  running: boolean;
  /** The project as verdicts name it; null while it is not known. */
  project: string | null;
  /** Every name that project goes by. */
  mine: readonly string[];
  /** The memories the agent of this session wrote or was given: it has read them. */
  read: ReadonlySet<string>;
  wrote: ReadonlySet<string>;
  /** The clock of every age on the tab. */
  nowMs: number;
  rows: Readonly<Record<string, RowState>>;
  patch: (key: string, part: RowState) => void;
  useful: (m: Memory, now: readonly MemoryVerdict[], on: boolean) => void;
  setAside: (m: Memory, now: readonly MemoryVerdict[], kind: "wrong" | "not_here") => void;
  giveAgain: (m: Memory, now: readonly MemoryVerdict[], kind: "wrong" | "not_here") => void;
  /** Keeps what is right with the verdict. False when it was refused: the words stay in the field. */
  note: (m: Memory, now: readonly MemoryVerdict[], text: string) => Promise<boolean>;
  closeReports: (m: Memory, reports: readonly MemoryReport[]) => void;
  openReports: (m: Memory, reports: readonly MemoryReport[]) => void;
  /** Corrections written from this tab, by the key of the old memory. */
  corrected: ReadonlyMap<string, Correction>;
  /** New memories that he took back: saved ones, and corrections. They are in no list any more. */
  takenBack: ReadonlySet<string>;
  correct: (old: Memory, by: Correction) => void;
  undoCorrect: (old: Memory, by: { kb: string; id: string }) => void;
  /** Saved from this tab and not taken back, the newest first. */
  added: readonly Memory[];
  add: (m: Memory) => void;
  undoAdd: (m: Memory) => Promise<void>;
  /** The form, in the place of the lists. `right`: his words about what is right. */
  openForm: (fix: { old: MemoryRead; right: string }) => void;
  /** Said to a screen reader. */
  say: (text: string) => void;
  /** Puts the keyboard in the field of the tab. */
  toField: () => void;
}

export const wordsOf = (e: unknown, fallback: string): string => {
  if (e instanceof KnowledgeWriteError) return isGone(e) ? "This memory no longer exists." : e.message;
  if (e instanceof ApiError) return e.problem?.detail || e.problem?.title || e.message;
  return fallback;
};

/** The memories he asked the agent about, by terminal, for this page load: on a phone the tab leaves the page with the
 * request, and its Undo must still say that the request may be on the prompt. */
const askedOn = new Set<string>();
const askedKey = (termId: string, key: string): string => `${termId} ${key}`;

const DeskContext = createContext<Desk | null>(null);
export const DeskProvider = DeskContext.Provider;
export function useDesk(): Desk {
  const desk = useContext(DeskContext);
  if (desk === null) throw new Error("a memory outside the Knowledge tab");
  return desk;
}

const refresh = (qc: QueryClient, m: { kb: string; id: string }): void => {
  void qc.invalidateQueries({ queryKey: memoryKey(m.kb, m.id) });
  void qc.invalidateQueries({ queryKey: ASIDE_KEY });
  // No event says that a report was closed.
  void qc.invalidateQueries({ queryKey: ["sessions", "knowledge"] });
};

type Facts = Pick<Desk, "termId" | "harness" | "sid" | "agent" | "running" | "project" | "mine" | "read" | "wrote" | "nowMs" | "openForm" | "say" | "toField">;

export function useNewDesk(facts: Facts): Desk {
  const qc = useQueryClient();
  const [rows, setRows] = useState<Record<string, RowState>>({});
  const now = useRef(rows);
  const [corrected, setCorrected] = useState<ReadonlyMap<string, Correction>>(new Map());
  const [takenBack, setTakenBack] = useState<ReadonlySet<string>>(new Set());
  const [added, setAdded] = useState<readonly Memory[]>([]);
  /** The last press on each memory, and when it is through. */
  const line = useRef(new Map<string, { n: number; done: Promise<unknown> }>());
  const fact = useRef(facts);
  useEffect(() => {
    fact.current = facts;
  });

  const patch = useCallback((key: string, part: RowState): void => {
    if ("asked" in part) askedOn[part.asked ? "add" : "delete"](askedKey(fact.current.termId, key));
    now.current = { ...now.current, [key]: { ...now.current[key], ...part } };
    setRows(now.current);
  }, []);

  const press = useCallback(
    async (m: Memory, part: RowState, call: () => Promise<readonly MemoryVerdict[] | void>): Promise<boolean> => {
      const key = memKey(m);
      const before = now.current[key] ?? {};
      patch(key, part);
      const last = line.current.get(key);
      const n = (last?.n ?? 0) + 1;
      const own = added.some((a) => memKey(a) === key);
      const done = (last?.done ?? Promise.resolve()).then(() => (own ? onceIndexed(call) : call()));
      line.current.set(key, { n, done: done.catch(() => undefined) });
      const newest = (): boolean => line.current.get(key)?.n === n;
      try {
        const verdicts = await done;
        if (newest() && verdicts) patch(key, { said: { verdicts, at: Date.now() } });
        return true;
      } catch (e) {
        if (newest()) {
          patch(key, {
            asking: before.asking,
            just: before.just,
            closed: before.closed,
            asked: before.asked,
            late: before.late,
            // One that was on its way then has been answered since: the next read says what it came to.
            said: before.said === undefined || before.said.at === Infinity ? undefined : before.said,
          });
        }
        toast.err(wordsOf(e, "kb did not answer. Try again."));
        return false;
      } finally {
        refresh(qc, m);
      }
    },
    [added, patch, qc],
  );

  /** The reports of the open row, in what was read of it: the next read brings the server's. */
  const putReports = useCallback(
    (m: Memory, reports: readonly MemoryReport[]): void => {
      qc.setQueryData<MemoryRead>(memoryKey(m.kb, m.id), (was) => (was === undefined ? was : { ...was, about: { ...was.about, reports: [...reports] } }));
    },
    [qc],
  );

  const acts = useMemo(() => {
    const coming = (verdicts: readonly MemoryVerdict[]): RowState => ({ said: { verdicts, at: Infinity } });
    const at = (kind: "wrong" | "not_here"): string | undefined => (kind === "not_here" ? (fact.current.project ?? undefined) : undefined);
    return {
      useful: (m: Memory, was: readonly MemoryVerdict[], on: boolean): void => {
        fact.current.say(on ? "Marked useful" : "Mark taken away");
        void press(m, { just: on, asking: false, late: false, ...coming(on ? withVerdict(was, "useful") : withoutVerdict(was, "useful")) }, () => (on ? putVerdict(m.kb, m.id, "useful") : takeVerdict(m.kb, m.id, "useful")));
      },
      setAside: (m: Memory, was: readonly MemoryVerdict[], kind: "wrong" | "not_here"): void => {
        const project = at(kind);
        const more = project === undefined ? {} : { project };
        fact.current.say(kind === "wrong" ? "Set aside" : "Set aside in this project");
        void press(m, { just: false, asking: false, late: false, asked: false, ...coming(withVerdict(was, kind, more)) }, () => putVerdict(m.kb, m.id, kind, more));
      },
      giveAgain: (m: Memory, was: readonly MemoryVerdict[], kind: "wrong" | "not_here"): void => {
        const project = at(kind);
        fact.current.say("Undone");
        void press(m, { asked: false, late: askedOn.has(askedKey(fact.current.termId, memKey(m))), ...coming(withoutVerdict(was, kind, project)) }, () => takeVerdict(m.kb, m.id, kind, project));
      },
      note: (m: Memory, was: readonly MemoryVerdict[], text: string): Promise<boolean> =>
        press(m, coming(was.map((v) => (v.verdict === "wrong" ? { ...v, note: text === "" ? undefined : text } : v))), () => putVerdict(m.kb, m.id, "wrong", { note: text })),
      closeReports: (m: Memory, reports: readonly MemoryReport[]): void => {
        fact.current.say("Report closed");
        void press(m, { closed: reports }, async () => {
          for (const r of reports) await resolveComment(m.kb, m.id, r.comment_id);
        });
      },
      openReports: (m: Memory, reports: readonly MemoryReport[]): void => {
        fact.current.say("Undone");
        putReports(m, reports);
        void press(m, { closed: undefined }, async () => {
          for (const r of reports) await unresolveComment(m.kb, m.id, r.comment_id);
        });
      },
    };
  }, [press, putReports]);

  const correct = useCallback(
    (old: Memory, by: Correction): void => {
      rememberOwn(memKey(by));
      setCorrected((all) => new Map(all).set(memKey(old), by));
      patch(memKey(old), { open: true, asking: false, just: false, late: false });
      refresh(qc, old);
    },
    [patch, qc],
  );
  const undoCorrect = useCallback(
    (old: Memory, by: { kb: string; id: string }): void => {
      const mine = corrected.get(memKey(old));
      const undo = (): void => {
        setTakenBack((all) => new Set([...all].filter((k) => k !== memKey(by))));
        if (mine) setCorrected((all) => new Map(all).set(memKey(old), mine));
      };
      setTakenBack((all) => new Set(all).add(memKey(by)));
      setCorrected((all) => new Map([...all].filter(([k]) => k !== memKey(old))));
      patch(memKey(old), { late: askedOn.has(askedKey(fact.current.termId, memKey(old))), asked: false });
      fact.current.say("The old one is back");
      const call = (): Promise<unknown> => undoCorrection(by.kb, by.id);
      void (mine ? onceIndexed(call) : call())
        .catch((e: unknown) => {
          undo();
          toast.err(wordsOf(e, "kb did not answer. Try again."));
        })
        .finally(() => refresh(qc, old));
    },
    [corrected, patch, qc],
  );

  const add = useCallback(
    (m: Memory): void => {
      rememberOwn(memKey(m));
      setAdded((all) => [m, ...all]);
      patch(memKey(m), { open: true, fresh: true });
    },
    [patch],
  );
  const undoAdd = useCallback(async (m: Memory): Promise<void> => {
    setAdded((all) => all.filter((a) => memKey(a) !== memKey(m)));
    setTakenBack((all) => new Set(all).add(memKey(m)));
    fact.current.say("Undone");
    try {
      await onceIndexed(() => undoSave(m.kb, m.id));
    } catch (e) {
      setTakenBack((all) => new Set([...all].filter((k) => k !== memKey(m))));
      setAdded((all) => [m, ...all]);
      toast.err(wordsOf(e, "kb did not answer. The memory is still there."));
    }
  }, []);

  return useMemo(
    () => ({ ...facts, rows, patch, ...acts, corrected, takenBack, correct, undoCorrect, added, add, undoAdd }),
    [facts, rows, patch, acts, corrected, takenBack, correct, undoCorrect, added, add, undoAdd],
  );
}
