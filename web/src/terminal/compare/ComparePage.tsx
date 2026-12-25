// The answers of several terminals to one question, next to each other as they come in: one column each, the question
// once above them, and under them a field to ask all again. The terminals are in the address (`compareUrl.ts`), the
// question is kept in this browser (`lastQuestion.ts`). On a phone one column shows at a time, under a strip of names;
// a swipe or a tap goes to the next.
//
// It must not import the engine or `@xterm/*` (`no-static-xterm.test.ts`).

import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState, type ReactElement } from "react";
import { Link, useLocation, useNavigate } from "react-router-dom";
import { useQueryClient } from "@tanstack/react-query";
import { StateCard } from "@kb/ui/StateCard";
import { useDocumentTitle } from "../../hooks/useDocumentTitle";
import { useIsMobile } from "../../hooks/useIsMobile";
import { LIVE_SESSIONS_KEY, useLiveSessions } from "../../hooks/useLiveSessions";
import { useNowTick } from "../../hooks/useNowTick";
import type { TailPace } from "../../hooks/useConvTail";
import { isEditableTarget } from "../../lib/keymap";
import { useReaderLook } from "../convview/useReaderLook";
import { RunBadge } from "../hub/RunBadge";
import { nearestScrollDelta } from "../hub/railModel";
import { buildHubUrl, type HubRow } from "../hub/termHub";
import { useSwitchRows } from "../hub/useSwitchRows";
import { useTerms } from "../useTerms";
import { AskAgain } from "./AskAgain";
import { CompareColumn } from "./CompareColumn";
import { columnNames, isFinished, progressText, sessionOf, type Asked } from "./compareModel";
import { parseCompare } from "./compareUrl";
import { useLastQuestion } from "./lastQuestion";
import { createPace } from "./pace";
import { scrollTogether } from "./together";
import "./compare.css";

/** A question longer than this, or of more lines, is folded. */
const LONG_CHARS = 240;
const LONG_LINES = 3;

/** A layer over the page has the keyboard. */
const LAYER = 'dialog[open], [role="dialog"][aria-modal="true"]';
/** Boxes that take the arrows left and right themselves. */
const WIDE = ".kb-cvmd__pre, .kb-cvmd__tablewrap, .katex-display";

/** Bring `el` into the sideways view of `box`, which alone moves. */
function reveal(box: HTMLElement | null, el: Element | null | undefined): void {
  if (box === null || !el) return;
  const view = box.getBoundingClientRect();
  const item = el.getBoundingClientRect();
  const delta = nearestScrollDelta(view.left, view.right, item.left, item.right, 0);
  if (Math.abs(delta) >= 1) box.scrollLeft += delta;
}

function Question({ text }: { text: string }): ReactElement {
  const long = text.length > LONG_CHARS || text.split("\n").length > LONG_LINES;
  const [all, setAll] = useState(false);
  const open = all || !long;
  return (
    <div className="kb-compare__question" data-testid="compare-question">
      <p className="kb-compare__you" id="kb-compare-you">
        You asked
      </p>
      <p
        className="kb-compare__asked"
        data-folded={open ? undefined : ""}
        dir="auto"
        {...(long && open ? { tabIndex: 0, role: "group", "aria-labelledby": "kb-compare-you" } : {})}
      >
        {text}
      </p>
      {long ? (
        <button type="button" className="kb-compare__btn" data-testid="compare-question-all" aria-expanded={all} onClick={() => setAll(!all)}>
          {all ? "Show less" : "Show all"}
        </button>
      ) : null}
    </div>
  );
}

export function ComparePage(): ReactElement {
  useDocumentTitle("Compare answers");
  const { search } = useLocation();
  const ids = useMemo(() => parseCompare(search), [search]);
  if (ids.length < 2) {
    return (
      <div className="kb-page kb-page--pad" data-testid="compare-none">
        <StateCard
          kind="empty"
          headingLevel={1}
          title="Nothing to compare"
          reason="Send one message to two or more terminals first, with Send to several on the Terminals page."
          actions={[{ label: "Terminals", key: "hub", href: buildHubUrl() }]}
          renderLink={(href, children) => <Link to={href}>{children}</Link>}
        />
      </div>
    );
  }
  return <Columns key={ids.join(",")} ids={ids} />;
}

function Columns({ ids }: { ids: readonly string[] }): ReactElement {
  const qc = useQueryClient();
  const navigate = useNavigate();
  const { key: entry } = useLocation();
  const now = useNowTick();
  const phone = useIsMobile();
  const terms = useTerms();
  const live = useLiveSessions();
  const listed = useSwitchRows();
  const rows = useMemo(() => ids.map((id) => listed.find((r) => r.term.id === id) ?? null), [ids, listed]);
  const names = useMemo(() => columnNames(ids, rows), [ids, rows]);
  const last = useLastQuestion();
  const question = last !== null && ids.some((id) => last.asked.includes(id)) ? last : null;
  const askedOf = (id: string): Asked | null => (question !== null && question.asked.includes(id) ? question : null);
  const [pace] = useState<TailPace>(createPace);
  // A terminal that ends, or is removed, is bound to nothing: its answer is still that of the session it had.
  const sids = useRef(new Map<string, string>());
  ids.forEach((id, i) => {
    const sid = sessionOf(rows[i]);
    if (sid !== undefined) sids.current.set(id, sid);
  });
  const sidOf = (id: string, row: HubRow | null): string | undefined => sessionOf(row) ?? (row === null || row.run === "ended" ? sids.current.get(id) : undefined);

  const page = useRef<HTMLElement>(null);
  const cols = useRef<HTMLDivElement>(null);
  const strip = useRef<HTMLElement>(null);
  const look = useReaderLook(page, phone);

  const [current, setCurrent] = useState<string>(() => ids[0]);
  /** The column that is to be brought into view, and whether it gets the keyboard, once it can take it. */
  const [going, setGoing] = useState<{ id: string; keyboard: boolean } | null>(null);
  const columnOf = (id: string): HTMLElement | null => cols.current?.querySelector<HTMLElement>(`[data-compare-column="${id}"]`) ?? null;
  const bodyOf = (id: string): HTMLElement | null => cols.current?.querySelector<HTMLElement>(`[data-compare-body="${id}"]`) ?? null;
  const show = (id: string, keyboard: boolean): void => {
    setCurrent(id);
    setGoing({ id, keyboard });
  };
  useLayoutEffect(() => {
    if (going === null) return;
    reveal(cols.current, columnOf(going.id));
    if (going.keyboard) bodyOf(going.id)?.focus({ preventScroll: true });
  }, [going]);
  useLayoutEffect(() => {
    reveal(strip.current, strip.current?.querySelector('[aria-current="true"]'));
  }, [current]);
  const onHere = useCallback((id: string): void => setCurrent(id), []);
  // A swipe on a phone: the column that shows most of itself is the current one.
  const onSwiped = (): void => {
    const box = cols.current;
    if (!phone || box === null || box.clientWidth === 0) return;
    const { left } = box.getBoundingClientRect();
    let best: { id: string; off: number } | null = null;
    for (const id of ids) {
      const el = columnOf(id);
      if (el === null) continue;
      const off = Math.abs(el.getBoundingClientRect().left - left);
      if (best === null || off < best.off) best = { id, off };
    }
    if (best !== null) setCurrent(best.id);
  };

  const [together, setTogether] = useState(false);
  const [follow] = useState<ReturnType<typeof scrollTogether>>(scrollTogether);
  const bodies = useCallback((): HTMLElement[] => [...(cols.current?.querySelectorAll<HTMLElement>("[data-compare-body]") ?? [])], []);
  const joined = together && !phone;
  const onScrolled = useCallback(
    (box: HTMLElement): void => {
      if (joined) follow(box, bodies());
    },
    [joined, follow, bodies],
  );
  const toggleTogether = (): void => {
    const lead = bodyOf(current);
    if (!together && lead !== null) follow(lead, bodies());
    setTogether(!together);
  };

  const onKey = (e: KeyboardEvent): void => {
    if (e.defaultPrevented || e.isComposing || e.ctrlKey || e.altKey || e.metaKey || e.shiftKey) return;
    if (isEditableTarget(e.target) || document.querySelector(LAYER) !== null) return;
    if (e.key === "Escape") {
      e.preventDefault();
      // The first entry of the tab has no page of this app behind it.
      if (entry === "default") void navigate(buildHubUrl());
      else void navigate(-1);
      return;
    }
    if (e.key !== "ArrowLeft" && e.key !== "ArrowRight") return;
    if (e.target instanceof Element && e.target.closest(WIDE) !== null) return;
    e.preventDefault();
    // Nothing here has the keyboard yet: it goes to the current column first. A phone shows that one already.
    const inside = phone || page.current?.contains(document.activeElement) === true;
    const at = ids.indexOf(current) + (inside ? (e.key === "ArrowRight" ? 1 : -1) : 0);
    if (at >= 0 && at < ids.length) show(ids[at], true);
  };
  const keyRef = useRef(onKey);
  keyRef.current = onKey;
  useEffect(() => {
    const listen = (e: KeyboardEvent): void => keyRef.current(e);
    window.addEventListener("keydown", listen);
    return () => window.removeEventListener("keydown", listen);
  }, []);

  if (terms.isLoading || (live.loading && terms.terms.length > 0)) return <StateCard kind="loading" title="Loading the answers" />;
  if (terms.isError && terms.terms.length === 0) {
    return (
      <div data-testid="compare-error">
        <StateCard
          kind="degraded"
          title="Cannot read the terminals"
          reason="The daemon did not answer."
          actions={[
            {
              label: "Retry",
              key: "retry",
              onClick: () => {
                void qc.invalidateQueries({ queryKey: ["terms"] });
                void qc.invalidateQueries({ queryKey: LIVE_SESSIONS_KEY });
              },
            },
          ]}
        />
      </div>
    );
  }

  const finished = rows.filter((r, i) => isFinished(r, askedOf(ids[i]), now)).length;
  const asking = rows.filter((r) => r?.run === "needs").length;

  return (
    <section className={`kb-compare${phone ? " kb-compare--phone" : ""}`} data-testid="compare-page" data-n={ids.length} aria-labelledby="kb-compare-title" ref={page}>
      <header className="kb-compare__top">
        <h1 className="kb-compare__title" id="kb-compare-title">
          Compare answers
        </h1>
        <span className="kb-compare__count" role="status" data-testid="compare-count">
          {progressText(finished, asking, ids.length)}
        </span>
        {phone ? null : (
          <button type="button" role="switch" aria-checked={together} className="kb-compare__btn kb-compare__switch" data-testid="compare-together" title="Scroll one answer and the others go with it" onClick={toggleTogether}>
            <span className="kb-compare__knob" aria-hidden="true" />
            Scroll together
          </button>
        )}
        <Link className="kb-compare__btn kb-compare__btn--end" to={buildHubUrl()} data-testid="compare-hub">
          Terminals
        </Link>
      </header>
      {question !== null ? (
        <Question key={question.at} text={question.text} />
      ) : (
        <p className="kb-compare__note" data-testid="compare-unknown">
          This browser does not know what was asked, so each column shows the last answer.
        </p>
      )}
      <nav className="kb-compare__strip" aria-label="Terminals that are compared" ref={strip}>
        {ids.map((id, i) => {
          const { name, hint } = names[i];
          const run = rows[i]?.run ?? "ended";
          return (
            <button key={id} type="button" className="kb-compare__tab" data-testid="compare-tab" data-term={id} aria-current={id === current ? "true" : undefined} onClick={() => show(id, !phone)}>
              <span className="kb-compare__tabname" dir="auto" title={hint === null ? name : `${name}, ${hint}`}>
                {hint ?? name}
              </span>
              <RunBadge run={run} />
            </button>
          );
        })}
      </nav>
      <div className="kb-compare__cols" data-testid="compare-columns" ref={cols} onScroll={onSwiped}>
        {ids.map((id, i) => {
          const row = rows[i];
          const sid = sidOf(id, row);
          return (
            <CompareColumn
              // Another session or another question is another answer, read afresh.
              key={`${id} ${sid ?? ""} ${question?.at ?? 0}`}
              id={id}
              sid={sid}
              row={row}
              name={names[i].name}
              hint={names[i].hint}
              question={question}
              asked={askedOf(id) !== null}
              now={now}
              phone={phone}
              away={phone && id !== current}
              look={look}
              pace={pace}
              onHere={onHere}
              onScrolled={onScrolled}
            />
          );
        })}
      </div>
      <AskAgain ids={ids} rows={rows} phone={phone} onLeave={() => show(current, true)} />
    </section>
  );
}
