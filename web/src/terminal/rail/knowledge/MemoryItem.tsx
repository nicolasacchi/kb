// KNOW2 - one memory in a list of the Knowledge tab. Closed it is one button: title, one sentence, a quiet line. Open
// it is the whole text, and under it what he can do (`Verdict.tsx`). Every string is a React text node: titles and
// texts are memory text, never markup.

import { useId, useLayoutEffect, useRef, type ReactElement, type RefObject } from "react";
import { useDesk, type Desk, type RowState } from "./desk";
import { agoText, firstSentence, memKey, placeText, rowTitle, saidOf, type Memory } from "./knowledgeRows";
import { useMemoryRead } from "./useKnowledge";
import { NewDot } from "../shared/ListSwitch";
import { isGone } from "./verdictApi";
import { Verdict, type Go, type Judged } from "./Verdict";

const CLOSED: RowState = {};
const SENTENCE = 300;

/** Puts the keyboard on a button of the row once it is there, and what the press opened into view by the least movement. */
function useGo(row: RefObject<HTMLLIElement | null>): Go {
  const want = useRef<readonly string[] | null>(null);
  const had = useRef(false);
  useLayoutEffect(() => {
    const box = row.current;
    if (box === null) return;
    const to = want.current?.map((act) => box.querySelector<HTMLElement>(`[data-act="${act}"]`)).find((el) => el !== null);
    if (to) {
      want.current = null;
      to.focus({ preventScroll: true });
      box.querySelector(".kb-know__judge")?.scrollIntoView?.({ block: "nearest" });
    } else if (had.current && document.activeElement === document.body) {
      // The button he was on is gone (a press that was refused): the row itself keeps the keyboard.
      box.querySelector<HTMLElement>('[data-act="open"]')?.focus({ preventScroll: true });
    }
    had.current = box.contains(document.activeElement);
  });
  return (...acts) => {
    want.current = acts;
  };
}

/** What the row says under the title. One height whatever it says. */
function quietLine(m: Memory, j: Judged, desk: Desk): string {
  if (j.gone) return "no longer exists";
  const { wrong, here, useful } = saidOf(j.verdicts, desk.project);
  const pinned = (j.about?.pinned ?? m.found?.pinned) ? "pinned" : "";
  if (j.by !== undefined) return "corrected";
  if (j.about?.forgotten) return "forgotten";
  if (wrong) return ["set aside, wrong or old", pinned].filter(Boolean).join(", ");
  if (here) return [`set aside in ${desk.project}`, pinned].filter(Boolean).join(", ");
  const age = agoText(j.about?.created_unix ?? m.found?.created, desk.nowMs);
  return [j.reports.length > 0 ? "reported" : "", useful ? "useful" : "", placeText(j.about === undefined ? m : { ...m, about: j.about }), age, pinned].filter(Boolean).join(", ");
}

/** `asOf`: when the list that holds it was read (ms). `isNew`: he has not seen it yet. */
export function MemoryItem({ m, asOf, isNew = false }: { m: Memory; asOf: number; isNew?: boolean }): ReactElement {
  const desk = useDesk();
  const key = memKey(m);
  const st = desk.rows[key] ?? CLOSED;
  const open = st.open === true;
  const q = useMemoryRead(m.kb, m.id, open);
  const row = useRef<HTMLLIElement>(null);
  const go = useGo(row);
  const body = useId();

  // The newest of what was read: the list, the open row's own read, the answer to his last press.
  const own = q.data !== undefined && (m.about === undefined || q.dataUpdatedAt >= asOf) ? q.data : undefined;
  const about = own?.about ?? m.about;
  const at = own === undefined ? asOf : q.dataUpdatedAt;
  const verdicts = st.said !== undefined && st.said.at >= at ? st.said.verdicts : (about?.verdicts ?? m.found?.verdicts ?? []);
  const wrote = desk.corrected.get(key);
  const old = about?.replaced_by;
  const by = wrote ?? (old === undefined || old.forgotten || desk.takenBack.has(memKey(old)) ? undefined : old);
  const closed = st.closed ?? [];
  const judged: Judged = {
    gone: m.text === undefined && q.isError && isGone(q.error),
    about,
    verdicts,
    by,
    reports: (about?.reports ?? []).filter((r) => !closed.some((c) => c.comment_id === r.comment_id)),
  };

  const title = rowTitle({ title: q.data?.title ?? m.title });
  const text = q.data?.text ?? m.text;
  const sentence = about?.sentence || m.found?.sentence || (m.text === undefined ? "" : firstSentence(m.text, SENTENCE));
  const failed = q.isError && !judged.gone && text === undefined;
  const toggle = (): void => desk.patch(key, { open: !open, asking: false, just: false, late: false, fresh: false, closed: undefined });

  return (
    <li ref={row} className="kb-know__row" data-testid="kn-row" data-key={key} data-open={open ? "" : undefined}>
      <button type="button" className="kb-know__head" data-act="open" aria-expanded={open} aria-controls={open ? body : undefined} onClick={toggle}>
        <span className="kb-know__title" data-testid="kn-title">
          {isNew ? <NewDot /> : null}
          {title}
        </span>
        {!open && sentence !== "" && sentence !== title ? <span className="kb-know__sentence">{sentence}</span> : null}
        <span className="kb-know__quiet" data-testid="kn-quiet">
          {quietLine(m, judged, desk)}
        </span>
      </button>
      {open ? (
        <div id={body} className="kb-know__open">
          {judged.gone ? null : (
            <div className="kb-know__text" data-testid="kn-text">
              {(text ?? sentence).split("\n").map((p, i) => (p.trim() === "" ? null : <p key={i}>{p}</p>))}
            </div>
          )}
          {failed ? (
            <p className="kb-know__line" role="alert">
              <span>Could not read the whole text.</span>
              <button type="button" className="kb-panel__btn kb-panel__btn--quiet" data-act="again" onClick={() => void q.refetch()}>
                Try again
              </button>
            </p>
          ) : null}
          <Verdict m={{ ...m, title }} judged={judged} read={q.data} st={st} go={go} />
        </div>
      ) : null}
    </li>
  );
}
