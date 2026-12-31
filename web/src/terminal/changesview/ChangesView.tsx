// Review changes: every file an agent changed in its terminal's folder, one after the other, with a comment on any
// line, and all comments to the agent in one message.
//
// It lies over the whole window, and what is under it stays as it is: the terminal is connected, the page is inert
// meanwhile (`coverPage.ts`). The address opens and closes it (`changesUrl.ts`). What is typed here lives in
// `reviewStore.ts`; here is only what the reader looks at. Closing gives the keyboard back to what had it, else to
// the terminal.
//
// A chunk of its own (`routes/termPage.tsx`). It must not import the engine or `@xterm/*` (`no-static-xterm.test.ts`).

import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState, type KeyboardEvent as ReactKeyboardEvent, type ReactElement } from "react";
import { Icon } from "@kb/ui/icons";
import { IconBtn } from "@kb/ui/IconBtn";
import { LoadingRows } from "@kb/ui/LoadingRows";
import { Sheet } from "@kb/ui/Sheet";
import { StateCard } from "@kb/ui/StateCard";
import { useCloseRequest } from "@kb/ui/useCloseRequest";
import type { TermChangedFile } from "../../api/generated/TermChangedFile";
import type { TermCopy } from "../../api/generated/TermCopy";
import { usePhonePanel } from "../../hooks/useIsMobile";
import { isEditableTarget, isSingleKey } from "../../lib/keymap";
import { useSingleKeys } from "../../lib/singleKeys";
import { coverPage } from "../coverPage";
import { askFocus } from "../focusIntent";
import { FullscreenPortal } from "../FullscreenPortal";
import { RunBadge } from "../hub/RunBadge";
import { useSwitchRows } from "../hub/useSwitchRows";
import type { ChangesBase } from "../rail/changes/diffApi";
import type { Anchor } from "./anchor";
import { BASE_WORDS, emptyWords, failureWords, hasCommits, leftWords } from "./changesApi";
import { CommentCard } from "./CommentCard";
import { elsewhereWords, placeName, useCopies } from "./copies";
import { CopyChoice } from "./CopyChoice";
import { FileList } from "./FileList";
import { FileSection } from "./FileSection";
import {
  beginComment,
  deleteComment,
  isSeen,
  leaveComment,
  restoreComment,
  setSeen,
  sweepReviews,
  useReview,
  type ReviewComment,
} from "./reviewStore";
import { SendPanel } from "./SendPanel";
import { useChanges } from "./useChanges";
import "../rail/changes/changesRail.css";
import "./changesView.css";

const BASES: readonly ChangesBase[] = ["head", "branch"];
const NO_COMMENTS: readonly ReviewComment[] = [];
const GONE_WORDS = "This file is not in the list now. This is what you wrote about:";
/** What Tab can reach inside the view. */
const TABBABLE = 'a[href], button:not([disabled]), input:not([disabled]), textarea:not([disabled]), summary, [tabindex="0"]';

/** The comments by file. A file whose comments did not change keeps its list, so its section is not drawn again. */
function useByPath(comments: readonly ReviewComment[]): ReadonlyMap<string, readonly ReviewComment[]> {
  const held = useRef<ReadonlyMap<string, readonly ReviewComment[]>>(new Map());
  return useMemo(() => {
    const next = new Map<string, readonly ReviewComment[]>();
    for (const c of comments) next.set(c.path, [...(next.get(c.path) ?? []), c]);
    for (const [path, list] of next) {
      const was = held.current.get(path);
      if (was !== undefined && was.length === list.length && was.every((c, i) => c === list[i])) next.set(path, was);
    }
    held.current = next;
    return next;
  }, [comments]);
}

/** `el` is in the part of `box` that can be seen. */
function inSight(el: Element, box: Element): boolean {
  const a = el.getBoundingClientRect();
  const b = box.getBoundingClientRect();
  return a.bottom > b.top && a.top < b.bottom;
}

export interface ChangesViewProps {
  termId: string;
  /** The copy that is shown (`copies.ts`); null is the terminal's own folder. */
  copy: string | null;
  onCopy: (copy: string | null) => void;
  onClose: () => void;
}

export function ChangesView({ termId, copy, onCopy, onClose }: ChangesViewProps): ReactElement {
  const phone = usePhonePanel();
  const singleKeys = useSingleKeys();
  const row = useSwitchRows().find((r) => r.term.id === termId) ?? null;
  const [base, setBase] = useState<ChangesBase>("head");
  const { query, newer, refresh } = useChanges(termId, base, row?.live, copy);
  const review = useReview(termId);
  // A file of the same name in two copies is two files: only the comments of this one are drawn in it.
  const mineHere = useMemo(() => review.comments.filter((c) => (c.copy?.id ?? null) === copy), [review.comments, copy]);
  const byPath = useByPath(mineHere);
  const files = query.data?.files;
  const listed = useMemo(() => new Set(files?.map((f) => f.path)), [files]);
  const seen = useMemo(() => new Set(files?.filter((f) => isSeen(review, base, f, copy)).map((f) => f.path)), [files, review, base, copy]);
  const counts = useMemo(() => new Map([...byPath].map(([path, list]) => [path, list.length] as const)), [byPath]);
  const orphans = files === undefined ? NO_COMMENTS : review.comments.filter((c) => (c.copy?.id ?? null) !== copy || !listed.has(c.path));

  // Where else to look is asked only once there is nothing to see here.
  const place = query.data?.place;
  const nothing = query.data === undefined ? query.isError : emptyWords(query.data, base) !== null;
  const copies = useCopies(termId, nothing).data;
  const elsewhere = query.data !== undefined && hasCommits(query.data) ? null : elsewhereWords(copies, copy);

  const root = useRef<HTMLDivElement>(null);
  const scroller = useRef<HTMLDivElement>(null);
  const commentsBtn = useRef<HTMLButtonElement>(null);
  const [current, setCurrent] = useState<string | null>(null);
  const [editing, setEditing] = useState<string | null>(null);
  const [panel, setPanel] = useState(false);
  const [listOpen, setListOpen] = useState(false);
  const [deleted, setDeleted] = useState<ReviewComment | null>(null);

  // Over the page, with the keyboard; both are given back at the end.
  useLayoutEffect(() => {
    const el = root.current;
    if (el === null) return;
    const opener = document.activeElement instanceof HTMLElement && document.activeElement !== document.body ? document.activeElement : null;
    const uncover = coverPage(el);
    el.focus({ preventScroll: true });
    return () => {
      uncover();
      if (opener?.isConnected === true) opener.focus({ preventScroll: true });
      else askFocus(termId, { from: document.activeElement, touch: false });
    };
  }, [termId]);
  useEffect(() => sweepReviews(Date.now(), termId), [termId]);
  // What had the keyboard went with this render, and nothing took it: the view has it. On the page behind it the
  // next key would be a shortcut of that page.
  useEffect(() => {
    if (document.activeElement === document.body) root.current?.focus({ preventScroll: true });
  });

  // The entry behind this one is left once, however often it is asked.
  const closing = useRef(false);
  const latest = useRef({ onClose, editing, base, copy, place });
  latest.current = { onClose, editing, base, copy, place };
  const settle = useCallback((): void => {
    const { editing: id } = latest.current;
    if (id !== null) leaveComment(termId, id);
    setEditing(null);
  }, [termId]);
  const close = useCallback((): void => {
    if (closing.current) return;
    closing.current = true;
    settle();
    latest.current.onClose();
  }, [settle]);
  const closePanel = useCallback((): void => {
    setPanel(false);
    commentsBtn.current?.focus();
  }, []);
  // Android's Back takes the layer that opened last. Esc is handled below, where the layers are known.
  const onlyBack = { ignoreEscape: () => true };
  useCloseRequest(true, close, onlyBack);
  useCloseRequest(panel, closePanel, onlyBack);

  // -- where the reader is ----------------------------------------------------------------------------------------
  const sectionOf = useCallback(
    (path: string): HTMLElement | null =>
      [...(scroller.current?.querySelectorAll<HTMLElement>("[data-path]") ?? [])].find((el) => el.dataset.path === path) ?? null,
    [],
  );
  /** The file at the top of the long list. */
  const topPath = useCallback((): string | null => {
    const box = scroller.current;
    if (box === null) return null;
    const top = box.getBoundingClientRect().top + 1;
    let at: string | null = null;
    for (const el of box.querySelectorAll<HTMLElement>("[data-path]")) {
      if (at !== null && el.getBoundingClientRect().top > top) break;
      at = el.dataset.path ?? null;
    }
    return at;
  }, []);
  const frame = useRef(0);
  const onScroll = (): void => {
    if (frame.current !== 0) return;
    frame.current = window.requestAnimationFrame(() => {
      frame.current = 0;
      setCurrent(topPath());
    });
  };
  useEffect(() => () => window.cancelAnimationFrame(frame.current), []);
  useEffect(() => setCurrent(topPath()), [files, topPath]);

  // The files above the one that was asked for get their lines as it comes near, and push it down: it is held at the
  // top until the reader moves by himself.
  const held = useRef<string | null>(null);
  const hold = useCallback((): void => {
    if (held.current !== null) sectionOf(held.current)?.scrollIntoView?.({ block: "start" });
  }, [sectionOf]);
  const letGo = (): void => {
    held.current = null;
  };
  const goFile = useCallback(
    (path: string): void => {
      held.current = path;
      hold();
      setCurrent(path);
      sectionOf(path)?.querySelector<HTMLElement>("[data-chg-head]")?.focus({ preventScroll: true });
    },
    [hold, sectionOf],
  );

  // -- what the reader does ---------------------------------------------------------------------------------------
  const onBegin = useCallback(
    (path: string, at: Anchor | null): void => {
      settle();
      setDeleted(null);
      const { base: against, copy: id, place: p } = latest.current;
      setEditing(beginComment(termId, against, path, at, id === null || p === undefined ? undefined : { id, name: placeName(p), folder: p.folder }));
    },
    [termId, settle],
  );
  const onEdit = useCallback(
    (id: string | null): void => {
      settle();
      setEditing(id);
    },
    [settle],
  );
  const onDelete = useCallback(
    (c: ReviewComment): void => {
      deleteComment(termId, c.id);
      setEditing((id) => (id === c.id ? null : id));
      setDeleted(c);
    },
    [termId],
  );
  const onSeen = useCallback(
    (f: TermChangedFile, on: boolean): void => {
      setSeen(termId, latest.current.base, f, on, latest.current.copy);
      // The section folds under the reader: its head stays where it can be seen.
      if (on) window.requestAnimationFrame(() => sectionOf(f.path)?.scrollIntoView?.({ block: "nearest" }));
    },
    [termId, sectionOf],
  );
  const choose = (next: ChangesBase): void => {
    if (next === base) return;
    settle();
    letGo();
    setBase(next);
    if (scroller.current !== null) scroller.current.scrollTop = 0;
  };
  const chooseCopy = (next: TermCopy): void => {
    settle();
    letGo();
    onCopy(next.own ? null : next.id);
    if (scroller.current !== null) scroller.current.scrollTop = 0;
  };

  // -- keys (documented in lib/keymap.ts) -------------------------------------------------------------------------
  const herePath = (): string | null => {
    const at = document.activeElement?.closest<HTMLElement>("[data-path]");
    return at && scroller.current?.contains(at) && inSight(at, scroller.current) ? (at.dataset.path ?? null) : topPath();
  };
  const stepFile = (dir: 1 | -1): void => {
    const list = files ?? [];
    const next = list[list.findIndex((f) => f.path === herePath()) + dir];
    if (next !== undefined) goFile(next.path);
  };
  const stepChange = (dir: 1 | -1): void => {
    const box = scroller.current;
    if (box === null) return;
    const stops = [...box.querySelectorAll<HTMLElement>("[data-chg-stop]")];
    const at = document.activeElement;
    const top = box.getBoundingClientRect().top;
    const here = at !== null && box.contains(at) && inSight(at, box) ? at : null;
    const after = (el: Element): boolean => (here === null ? el.getBoundingClientRect().top >= top : (here.compareDocumentPosition(el) & Node.DOCUMENT_POSITION_FOLLOWING) !== 0);
    const next = dir === 1 ? stops.find(after) : stops.filter((el) => el !== here && !after(el)).pop();
    if (next === undefined) return;
    letGo();
    next.focus({ preventScroll: true });
    next.scrollIntoView?.({ block: "center" });
  };
  const comment = (): void => {
    const at = document.activeElement;
    if (at instanceof HTMLElement && at.dataset.line !== undefined) return at.click();
    const path = herePath();
    if (path !== null) onBegin(path, null);
  };
  const toggleSeen = (): void => {
    const list = files ?? [];
    const i = list.findIndex((f) => f.path === herePath());
    const f = list[i];
    if (f === undefined) return;
    const on = !seen.has(f.path);
    setSeen(termId, base, f, on, copy);
    // One that is seen is done with: on to the next that is not.
    const next = on ? [...list.slice(i + 1), ...list.slice(0, i)].find((x) => !seen.has(x.path)) : undefined;
    if (next !== undefined) goFile(next.path);
  };
  const acts: Readonly<Record<string, (() => void) | undefined>> = {
    n: () => stepFile(1),
    p: () => stepFile(-1),
    j: () => stepChange(1),
    k: () => stepChange(-1),
    c: comment,
    x: toggleSeen,
  };
  const onKey = (e: KeyboardEvent): void => {
    if (e.defaultPrevented || e.isComposing) return;
    // A dialog that opened over the view has the keyboard.
    if (document.querySelector("dialog[open]") !== null) return;
    if (e.key === "Escape") {
      e.preventDefault();
      // A key that is held down closes one layer.
      if (e.repeat) return;
      if (panel) closePanel();
      else if (listOpen) setListOpen(false);
      else if (editing !== null) settle();
      else close();
      return;
    }
    if (e.ctrlKey || e.metaKey || e.altKey || isEditableTarget(e.target) || listOpen) return;
    const act = acts[e.key];
    if (act === undefined) return;
    e.preventDefault();
    act();
  };
  const keyRef = useRef(onKey);
  keyRef.current = onKey;
  useEffect(() => {
    // On the window, in the bubble phase: the switch for single keys stops them below it (`lib/singleKeys.ts`).
    const listen = (e: KeyboardEvent): void => keyRef.current(e);
    window.addEventListener("keydown", listen);
    return () => window.removeEventListener("keydown", listen);
  }, []);
  /** Tab stays in the view, and the one-key shortcuts of the page behind it do nothing. */
  const onViewKey = (e: ReactKeyboardEvent<HTMLDivElement>): void => {
    if (isSingleKey(e.nativeEvent) && !isEditableTarget(e.target) && acts[e.key] === undefined) e.stopPropagation();
    if (e.key !== "Tab" || e.defaultPrevented) return;
    const all = [...e.currentTarget.querySelectorAll<HTMLElement>(TABBABLE)].filter((el) => el.tabIndex >= 0);
    const first = all[0];
    const end = all[all.length - 1];
    const at = document.activeElement;
    if (first === undefined || end === undefined) return;
    if (e.shiftKey ? at === first || at === e.currentTarget : at === end) {
      e.preventDefault();
      (e.shiftKey ? end : first).focus();
    }
  };

  // -- what is drawn ----------------------------------------------------------------------------------------------
  const n = review.comments.length;
  const words = query.data === undefined ? null : emptyWords(query.data, base, elsewhere);
  const other: ChangesBase = base === "head" ? "branch" : "head";
  const left = query.data === undefined ? [] : leftWords(query.data);
  const choice = nothing && elsewhere !== null ? (
    <div className="kb-chgv__places">
      <CopyChoice copies={copies} copy={copy} onChoose={chooseCopy} />
    </div>
  ) : null;

  const list =
    files === undefined ? (
      query.isError ? null : <LoadingRows rows={6} rowHeight={phone ? "var(--touch-min)" : "28px"} label="Loading the changed files" />
    ) : (
      <>
        <FileList
          files={files}
          seen={seen}
          comments={counts}
          current={current}
          onGo={(path) => {
            setListOpen(false);
            // The sheet gives the keyboard back as it goes; the file takes it after that.
            if (phone) window.requestAnimationFrame(() => goFile(path));
            else goFile(path);
          }}
        />
        {left.map((line) => (
          <p key={line} className="kb-chgv__quiet" data-testid="review-left">
            {line}
          </p>
        ))}
        {phone || files.length === 0 || !singleKeys ? null : (
          <p className="kb-chgv__keys">
            <kbd>j</kbd> <kbd>k</kbd> change, <kbd>n</kbd> <kbd>p</kbd> file, <kbd>c</kbd> comment, <kbd>x</kbd> seen, <kbd>Esc</kbd> close
          </p>
        )}
      </>
    );

  let main: ReactElement;
  if (query.data === undefined) {
    if (query.isError) {
      const w = failureWords(query.error, copy);
      main = (
        <>
          <StateCard kind={w.kind} title={w.title} reason={w.reason} actions={[{ label: "Retry", key: "retry", onClick: refresh }]} />
          {choice}
        </>
      );
    } else main = <LoadingRows rows={3} rowHeight="30vh" label="Loading the changes" />;
  } else if (words !== null) {
    const twoLists = query.data.state === "listed" || query.data.state === "on-base" || query.data.state === "no-base";
    main = (
      <>
        <StateCard
          kind={words.kind}
          title={words.title}
          reason={words.reason}
          actions={[...(twoLists ? [{ label: BASE_WORDS[other], key: "other-base", onClick: () => choose(other) }] : []), { label: "Refresh", key: "refresh", onClick: refresh }]}
        />
        {choice}
      </>
    );
  } else {
    main = (
      <>
        {(files ?? []).map((f) => {
          const mine = byPath.get(f.path) ?? NO_COMMENTS;
          return (
            <FileSection
              key={f.path}
              termId={termId}
              base={base}
              copy={copy}
              file={f}
              comments={mine}
              editing={mine.some((c) => c.id === editing) ? editing : null}
              seen={seen.has(f.path)}
              onSeen={onSeen}
              onBegin={onBegin}
              onEdit={onEdit}
              onDelete={onDelete}
              onSized={hold}
            />
          );
        })}
        {phone ? left.map((line) => <p key={line} className="kb-chgv__quiet">{line}</p>) : null}
      </>
    );
  }

  const name = row?.title ?? "";
  // The terminal's own folder is named only when it is a copy: a row says that too.
  const at = place !== undefined && (copy !== null || !place.main) ? ` in ${placeName(place)}` : "";
  return (
    <FullscreenPortal>
      <div
        ref={root}
        className={`kb-chgv${phone ? " kb-chgv--phone" : ""}`}
        role="dialog"
        aria-modal="true"
        aria-labelledby="kb-chgv-title"
        data-testid="review-changes"
        data-panel={panel ? "" : undefined}
        tabIndex={-1}
        onKeyDown={onViewKey}
      >
        <header className="kb-chgv__bar">
          <h1 className="kb-chgv__title kb-chgv__name" id="kb-chgv-title" title={place === undefined ? name : `${name}\n${place.folder}`}>
            Changes{at}{name === "" ? "" : ` of ${name}`}
          </h1>
          {row === null ? null : <RunBadge run={row.run} />}
          <div className="kb-chgv__bases" role="group" aria-label="Compare with">
            {BASES.map((b) => (
              <button key={b} type="button" className="kb-chgv__btn" data-testid={`review-base-${b}`} aria-pressed={b === base} onClick={() => choose(b)}>
                {BASE_WORDS[b]}
              </button>
            ))}
          </div>
          {query.data?.base_label ? (
            <span className="kb-chgv__since" data-testid="review-base-label">
              since {query.data.base_label}
            </span>
          ) : null}
          <span className="kb-chgv__baracts">
            {phone ? (
              <button type="button" className="kb-chgv__btn" data-testid="review-files" aria-haspopup="dialog" aria-expanded={listOpen} disabled={files === undefined} onClick={() => setListOpen(true)}>
                Files{files === undefined ? "" : ` (${files.length})`}
              </button>
            ) : null}
            <IconBtn
              label="Refresh"
              titleText="Read the changes again"
              icon={<Icon.Refresh aria-hidden="true" />}
              testId="review-refresh"
              className="kb-chgv__icon"
              disabled={query.isFetching}
              onClick={refresh}
            />
            <button
              ref={commentsBtn}
              type="button"
              className={`kb-chgv__btn${n > 0 ? " kb-chgv__btn--main" : ""}`}
              data-testid="review-comments"
              aria-expanded={panel}
              onClick={() => (panel ? closePanel() : setPanel(true))}
            >
              {n === 0 ? "Comments" : n === 1 ? "1 comment" : `${n} comments`}
            </button>
            <IconBtn label="Close" icon={<Icon.X aria-hidden="true" />} testId="review-close" keys="Esc" className="kb-chgv__icon" onClick={close} />
          </span>
        </header>
        <div className="kb-chgv__notices" role="status">
          {newer ? (
            <p className="kb-chgv__notice" data-testid="review-newer">
              The files changed since you opened this.{" "}
              <button type="button" className="kb-chgv__btn" data-testid="review-newer-show" onClick={refresh}>
                Show them as they are now
              </button>
            </p>
          ) : null}
          {query.isError && query.data !== undefined ? (
            <p className="kb-chgv__notice" data-testid="review-stale">
              The changes could not be read again. This is the list from before.{" "}
              <button type="button" className="kb-chgv__btn" onClick={refresh}>
                Retry
              </button>
            </p>
          ) : null}
          {deleted !== null ? (
            <p className="kb-chgv__notice" data-testid="review-deleted">
              Comment deleted.{" "}
              <button
                type="button"
                className="kb-chgv__btn"
                data-testid="review-undo"
                onClick={() => {
                  restoreComment(termId, deleted);
                  setDeleted(null);
                }}
              >
                Undo
              </button>
            </p>
          ) : null}
        </div>
        <div className="kb-chgv__main">
          {phone ? null : (
            <nav className="kb-chgv__side" aria-label="Changed files">
              {list}
            </nav>
          )}
          <div className="kb-chgv__scroll" ref={scroller} data-chg-scroll="" data-testid="review-scroll" onScroll={onScroll} onWheel={letGo} onTouchMove={letGo} onPointerDown={letGo} onKeyDown={letGo}>
            {main}
            {orphans.length > 0 ? (
              <section className="kb-chgv__file" data-testid="review-orphans">
                <h3 className="kb-chgv__title">Comments on other files</h3>
                {orphans.map((c) => (
                  <div key={c.id}>
                    <p className="kb-chgv__path" title={c.copy?.folder}>
                      {c.path}
                    </p>
                    <CommentCard termId={termId} c={c} editing={editing === c.id} onEdit={onEdit} onDelete={onDelete} lost={(c.copy?.id ?? null) === copy ? GONE_WORDS : `Written in ${c.copy?.name ?? "the folder this session started in"}:`} />
                  </div>
                ))}
              </section>
            ) : null}
          </div>
          {panel ? <SendPanel termId={termId} row={row} review={review} onClose={closePanel} /> : null}
        </div>
        {phone && listOpen ? (
          <Sheet open detent="full" onDetentChange={() => undefined} onClose={() => setListOpen(false)} title="Changed files" full="80dvh" id="kb-chgv-files">
            {list}
          </Sheet>
        ) : null}
      </div>
    </FullscreenPortal>
  );
}
