// "To check" on the Memory page: one question at a time, with two answers. Only what a person can answer is asked: the
// same memory saved twice, one that an agent says is wrong, one that a newer memory replaces. The daemon decides what
// is asked, which copy goes and what the other copy needs first (`GET /api/memory/triage`); here it is shown and
// carried out, after a confirm. Nothing waits = nothing is drawn.

import { useEffect, useRef, useState } from "react";
import { Link } from "react-router-dom";
import { useQueryClient } from "@tanstack/react-query";
import { useConfirm } from "../ConfirmProvider";
import { FORGET_WORDS } from "../MemoryActions";
import { forgetMemory, resolveComment, setMemoryLinks, type MemoryTriageItem } from "../../api/client";
import type { MemoryCopy } from "../../api/generated/MemoryCopy";
import { memoryTriageQuery } from "../../hooks/useMemoryTriage";
import { artifactHref } from "../../lib/artifactHref";
import { isPutOff, LATER_DAYS, putOff, usePutOff } from "../../lib/memoryLater";
import { lostText, reachText } from "../../lib/memoryWords";
import { groupedNumber } from "../../lib/numberText";
import { compactDate } from "../../lib/time";
import { toast } from "../../lib/toast";

const memoryKey = (m: { kb: string; id: string }) => `${m.kb}:${m.id}`;

/**
 * One question, whatever the order of the queue: the reason, the memory, and the other one of a pair or the comment
 * that says it is wrong. A memory can have two of those, and an answer to one is no answer to the other.
 */
export function questionKey(item: MemoryTriageItem): string {
  const other = item.other ? `:${memoryKey(item.other)}` : "";
  const comment = item.flag_comment_id ? `:${item.flag_comment_id}` : "";
  return `${item.reason_kind}:${memoryKey(item)}${other}${comment}`;
}

/** How a report begins that says no word is wrong (`NOT_NEEDED` of plugins/kb-memory/care/kb-memory-care). */
const NOT_NEEDED = "Not needed any more: ";
const isSpare = (item: MemoryTriageItem) => item.flag_reason?.startsWith(NOT_NEEDED) === true;

type Words = { title: string; yes: string; no: string };

function wordsOf(item: MemoryTriageItem): Words {
  switch (item.reason_kind) {
    case "flagged":
      if (isSpare(item)) return { title: "Is this one still needed?", yes: "Forget it", no: "Keep it" };
      return { title: "An agent says this is wrong", yes: "Forget it", no: "It is right" };
    case "superseded_not_forgotten":
      return { title: "A newer memory replaces this one", yes: "Forget the old one", no: "Not now" };
    default:
      return { title: "The same memory is saved twice", yes: `Forget ${goingCopy(item)}`, no: "Not now" };
  }
}

/** Which of two copies goes: the older one, unless the daemon found that a project would lose the memory that way. */
function goingCopy(item: MemoryTriageItem): string {
  const [goes, stays] = [item.copy?.created_unix, item.other?.created_unix];
  if (goes == null || stays == null || goes === stays) return "one copy";
  return goes < stays ? "the older copy" : "the newer copy";
}

export default function MemoryCheck({
  items,
  total,
  folded,
  onUnfold,
}: {
  items: MemoryTriageItem[];
  /** How many wait in all; `items` holds the first ones. */
  total: number;
  /** Say only how many wait: the answer came after the list was drawn, and a card would push it down. */
  folded: boolean;
  onUnfold: () => void;
}) {
  const confirm = useConfirm();
  const queryClient = useQueryClient();
  const later = usePutOff();
  // Answered here. The daemon needs a moment to write a forgotten memory down, and a pair whose other copy was just
  // forgotten must not be asked about: both would be gone.
  const [gone, setGone] = useState<ReadonlySet<string>>(new Set());
  const [answered, setAnswered] = useState<ReadonlySet<string>>(new Set());
  const [busy, setBusy] = useState(false);
  const headRef = useRef<HTMLHeadingElement | null>(null);

  const open = items.filter(
    (it) =>
      !gone.has(memoryKey(it)) &&
      !(it.other && gone.has(memoryKey(it.other))) &&
      !answered.has(questionKey(it)) &&
      !isPutOff(later, questionKey(it)),
  );
  // A queue read again while someone reads must not swap the question under them.
  const shown = useRef<string | null>(null);
  const item = open.find((it) => questionKey(it) === shown.current) ?? open.at(0);
  const key = item ? questionKey(item) : null;
  useEffect(() => {
    shown.current = key;
  }, [key]);

  // The next question takes the place of the one before it, buttons and all. The keyboard goes to its title, or a
  // second press of the same key would answer it unread.
  const moved = useRef(false);
  useEffect(() => {
    if (!moved.current) return;
    moved.current = false;
    headRef.current?.focus();
  }, [key]);

  const waiting = total - (items.length - open.length);
  if (folded) {
    return (
      <p className="kb-mempage__note" role="status" data-testid="memory-check-late">
        {item ? `To check: ${groupedNumber(waiting)}. ` : "No memory needs your answer."}
        {item && (
          <button type="button" className="kb-mempage__more" onClick={onUnfold}>
            Show
          </button>
        )}
      </p>
    );
  }
  if (!item || key === null) return null;
  const words = wordsOf(item);

  /** The question as the daemon has it now: another device may have answered it since this page was read. */
  const stillAsked = async (): Promise<boolean> => {
    const now = await queryClient.fetchQuery({ ...memoryTriageQuery, staleTime: 0 });
    const same = now.items.find((it) => questionKey(it) === key);
    return (
      !!same &&
      JSON.stringify([same.lost, same.other_links]) === JSON.stringify([item.lost, item.other_links])
    );
  };

  const forget = async () => {
    const ok = await confirm({
      ...FORGET_WORDS,
      body: (
        <>
          <p>{FORGET_WORDS.body}</p>
          {item.reason_kind === "duplicate" && <p>The other copy stays. {lostText(item.lost)}</p>}
        </>
      ),
    });
    if (!ok) return;
    setBusy(true);
    try {
      if (!(await stillAsked())) {
        toast.info("This changed in the meantime. Nothing was forgotten.");
        return;
      }
      // First the copy that stays gets the projects of the other one. If that fails nothing is forgotten.
      if (item.other && item.other_links) await setMemoryLinks(item.other.kb, item.other.id, item.other_links);
      await forgetMemory(item.kb, item.id);
      moved.current = true;
      setGone((prev) => new Set(prev).add(memoryKey(item)));
      toast.ok("Forgotten.");
      void queryClient.invalidateQueries({ queryKey: ["memories"] });
    } catch (e) {
      toast.err(`The memory was not forgotten: ${e instanceof Error ? e.message : String(e)}`);
    } finally {
      setBusy(false);
    }
  };

  const itIsRight = async () => {
    if (!item.flag_comment_id) return;
    setBusy(true);
    try {
      await resolveComment(item.kb, item.id, item.flag_comment_id);
      moved.current = true;
      setAnswered((prev) => new Set(prev).add(key));
      toast.ok(isSpare(item) ? "Kept." : "Noted: this memory is right.");
      void queryClient.invalidateQueries({ queryKey: ["memories"] });
    } catch (e) {
      toast.err(`This was not saved: ${e instanceof Error ? e.message : String(e)}`);
    } finally {
      setBusy(false);
    }
  };

  const notNow = () => {
    moved.current = true;
    putOff(key);
    toast.ok(`Hidden on this device for ${LATER_DAYS} days.`);
  };

  return (
    <section className="kb-memchk" data-testid="memory-check" data-kind={item.reason_kind} aria-label="To check">
      <h2 className="kb-memchk__count" ref={headRef} tabIndex={-1}>
        To check <span data-testid="memory-check-count">1 of {groupedNumber(waiting)}</span>
      </h2>
      <div className="kb-memchk__card" key={key}>
        <h3 className="kb-memchk__title">{words.title}</h3>
        <Question item={item} />
        <div className="kb-memchk__acts">
          <button
            type="button"
            className="kb-memchk__yes"
            data-testid="memory-check-yes"
            disabled={busy}
            onClick={() => void forget()}
          >
            {words.yes}
          </button>
          <button
            type="button"
            className="kb-memchk__no"
            data-testid="memory-check-no"
            disabled={busy || (item.reason_kind === "flagged" && !item.flag_comment_id)}
            onClick={item.reason_kind === "flagged" ? () => void itIsRight() : notNow}
          >
            {words.no}
          </button>
        </div>
      </div>
    </section>
  );
}

function Question({ item }: { item: MemoryTriageItem }) {
  const [both, setBoth] = useState(false);
  const { copy, other } = item;
  if (!copy || !other) {
    return (
      <>
        {copy ? (
          <Link className="kb-memchk__name" to={artifactHref(copy.kb, copy.source_relative)}>
            {copy.title}
          </Link>
        ) : (
          <span className="kb-memchk__name">{item.title}</span>
        )}
        {item.flag_reason && <p className="kb-memchk__why">{item.flag_reason}</p>}
      </>
    );
  }
  const pair = item.reason_kind === "duplicate";
  return (
    <>
      {copy.title === other.title && <p className="kb-memchk__name">{copy.title}</p>}
      <ul className="kb-memchk__pair">
        <Copy copy={copy} fate="This one goes" named={copy.title !== other.title} full={both} />
        <Copy copy={other} fate="This one stays" named={copy.title !== other.title} full={both} />
      </ul>
      {pair && (
        <p className="kb-memchk__why" data-testid="memory-check-lost" data-loses={item.lost ? "" : undefined}>
          {lostText(item.lost)}
        </p>
      )}
      {(copy.summary || other.summary) && (
        <button
          type="button"
          className="kb-memchk__both"
          data-testid="memory-check-both"
          aria-expanded={both}
          onClick={() => setBoth((v) => !v)}
        >
          {both ? "Show less" : "See both"}
        </button>
      )}
    </>
  );
}

function Copy({ copy, fate, named, full }: { copy: MemoryCopy; fate: string; named: boolean; full: boolean }) {
  const facts = [copy.created_unix == null ? "" : compactDate(copy.created_unix), `in ${copy.kb}`, reachText(copy.reach)];
  return (
    <li className="kb-memchk__copy" data-testid="memory-check-copy" data-id={copy.id}>
      <span className="kb-memchk__fate">{fate}</span>
      <Link className="kb-memchk__link" to={artifactHref(copy.kb, copy.source_relative)}>
        {named ? copy.title : "Open"}
      </Link>
      <span className="kb-memchk__facts">{facts.filter(Boolean).join(" · ")}</span>
      {full && copy.summary && <p className="kb-memchk__sum">{copy.summary}</p>}
    </li>
  );
}
