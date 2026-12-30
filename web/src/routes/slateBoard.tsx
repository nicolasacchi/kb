import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { useLocation, useParams, useSearchParams } from "react-router-dom";
import { useQuery } from "@tanstack/react-query";
import {
  useSlateBoard,
  useSlateHistory,
  useSlatePost,
  slateKey,
  SPA_PROV,
} from "../hooks/useSlates";
import { useDocumentTitle } from "../hooks/useDocumentTitle";
import { useIsMobile } from "../hooks/useIsMobile";
import { useActiveKb } from "../hooks/useActiveKb";
import { useCodeUrlForKb } from "../hooks/useCodeUrlForKb";
import { forgetScroll, useScrollRestoration } from "../hooks/useScrollRestoration";
import { useNowTick } from "../hooks/useNowTick";
import { isOverlayOpen } from "../hooks/useRovingCursor";
import { useConfirm } from "../components/ConfirmProvider";
import { toast } from "../lib/toast";
import { fetchIdentity } from "../api/client";
import { fetchSlatePostDetail, SlateApiError } from "../api/slates";
import { boardError, isNoBoard } from "../lib/boardWords";
import { isEditableTarget } from "../lib/keymap";
import { clearSlateDraft } from "../lib/slateDraft";
import { foldedText } from "../lib/slateFolded";
import {
  COLUMN_IDS,
  columnsOf,
  lanesOf,
  nowRows,
  readingOrder,
  warnRows,
  moveCursor,
} from "../lib/slateLanes";
import NowBand from "../components/slate/NowBand";
import SlateColumn, { EmptyColumns } from "../components/slate/SlateColumn";
import SlateComposer, { type ComposerSeed } from "../components/slate/SlateComposer";
import HistoryDrawer from "../components/slate/HistoryDrawer";
import { liveCoordinationHolder, type SlateCardActions } from "../components/slate/SlateCard";
import { LoadingRows } from "@kb/ui/LoadingRows";
import PostCard from "../components/slate/PostCard";
import type { SlateBoardCard } from "../api/slateTypes";

// SL4 — the board. A SECOND PRESENTER over the same pure projection the CLI
// digest renders (D25 / invariant #11's engine-plus-presenters rule): it
// adds every visual device the injected digest refuses (icons, colour, two
// card sizes, age steps, columns, swimlanes, drawings) and NOT ONE FACT the
// CLI cannot print.
//
// URL is the state, always (#23's "no second home" reflex):
//   /slates/:slug            the board
//   ?topic=<t>               the topic filter
//   ?history=1               the history drawer
//   ?post=<n>                open at post n (from a search result)
// `useScrollRestoration` declares ["history"] ephemeral so a drawer toggle
// doesn't fragment the board's scroll slot (#31). `post` is part of the key:
// a board opened at a post keeps its own place.
//
// `?post=` is revealed ONCE per history entry (`location.state.postShown`):
// coming back to the same entry restores the reader's own place instead of
// pulling it to the post again. A post the board does not draw gets one card
// on top; one that was seen here and leaves later (dropped, closed, another
// topic picked) gets none, so nothing pushes the board down while it is read.
// `location.state.from` (a path of this app) is where the back arrow leads, so
// every rewrite of the URL here has to carry the state along.
//
// The keyboard grammar (j/k/Enter/m/x/e/p/c/t/h) is DOC-SCOPED in
// `lib/keymap.ts` under `scope: "slates"` and dispatched by this route's own
// window listener — NOT by HotkeyRoot. That is the two-layer rule
// `keymap.ts` spells out: a `scope: "global"` binding would put `j`/`k`/`m`
// on the window while `useRovingCursor` and HotkeyRoot's own marks handler
// are also listening, and `preventDefault()` on one listener does not stop a
// sibling on the same target.

const SCROLL_EPHEMERAL: readonly string[] = ["history"];

type BoardState = { from?: unknown; postShown?: number } | null;

/** `?post=968` (or `%23968`); anything else asks for no post. */
function postNumber(raw: string | null): number | null {
  const m = /^#?([1-9]\d{0,15})$/.exec(raw ?? "");
  return m ? Number(m[1]) : null;
}

/** The back arrow's way, when the page that sent the reader here named itself. */
function backTo(from: unknown): { to: string; label: string } | undefined {
  if (typeof from !== "string" || !from.startsWith("/") || from.startsWith("//")) return undefined;
  return { to: from, label: /^\/search(\?|$)/.test(from) ? "Back to search results" : "Back" };
}

export default function SlateBoardRoute() {
  const { slug = "" } = useParams();
  const [params, setParams] = useSearchParams();
  const topic = params.get("topic");
  const historyOpen = params.get("history") === "1";
  // SLATE2: `?older=1` lists the aged posts the board folds.
  const older = params.get("older") === "1";
  const location = useLocation();
  const target = postNumber(params.get("post"));
  const state = location.state as BoardState;
  const arriving = target !== null && state?.postShown !== target;
  const isMobile = useIsMobile();
  const confirm = useConfirm();
  // D29 — a slate is per-PROJECT, not per-kb, so "the current kb" is the
  // SPA's own active-kb rule (#33: a pure function of the URL — `?kb=`, else
  // the cold-seeded first corpus), and its `code_url` is the validated one
  // every other kb-code link-out already uses. No `code_url` ⇒ `null` ⇒
  // nothing is fetched and no caption renders anywhere on the board.
  const activeKb = useActiveKb();
  const codeUrl = useCodeUrlForKb(activeKb ?? undefined);

  useDocumentTitle(slug ? `${slug} · board` : "Board");
  const scrollKey = `/slates/${slug}${params.toString() ? `?${params}` : ""}`;
  // Declared BEFORE the restore, so a fresh arrival at a post is not pulled
  // back to a place kept from an earlier visit.
  useEffect(() => {
    if (arriving) forgetScroll(scrollKey, SCROLL_EPHEMERAL);
  }, [arriving, scrollKey]);
  useScrollRestoration(scrollKey, SCROLL_EPHEMERAL);
  // Ages are `age_secs` from the daemon (D5 — no client clock invents one);
  // the tick is what re-renders them as the wall clock moves past a bucket
  // boundary, matching every other age surface in the SPA.
  useNowTick(30_000);

  const { board, loading, error, retry } = useSlateBoard(
    slug,
    topic ?? undefined,
    older,
  );
  const folded = board ? foldedText(board) : "";
  const history = useSlateHistory(slug, historyOpen);

  // `pin` is a UI convenience shown when the identity IS the operator; the
  // daemon checks only `origin: human` (§10 "Actions"), so a wrong answer
  // here hides a button, never grants one.
  const { data: identity } = useQuery({
    queryKey: ["identity"],
    queryFn: ({ signal }) => fetchIdentity(signal),
    staleTime: Infinity,
  });
  const isOperator = !!identity && identity.user === identity.operator;

  const [composerOpen, setComposerOpen] = useState(false);
  const [seed, setSeed] = useState<ComposerSeed | undefined>(undefined);
  const [swimlanes, setSwimlanes] = useState(false);
  const [cursor, setCursor] = useState<number | null>(null);
  const [flashSeq, setFlashSeq] = useState<number | null>(null);
  /// The `?post=` that has been on the board since the page opened.
  const [seenHere, setSeenHere] = useState<number | null>(null);
  const [openCols, setOpenCols] = useState<Record<string, boolean>>(() =>
    Object.fromEntries(COLUMN_IDS.map((id) => [id, true])),
  );
  const flashTimer = useRef<ReturnType<typeof setTimeout> | null>(null);

  const setParam = useCallback(
    (k: string, v: string | null) => {
      const next = new URLSearchParams(params);
      if (v === null) next.delete(k);
      else next.set(k, v);
      setParams(next, { replace: true, state: location.state });
    },
    [params, setParams, location.state],
  );

  const openHistory = useCallback(() => setParam("history", "1"), [setParam]);
  const closeHistory = useCallback(() => setParam("history", null), [setParam]);

  const post = useSlatePost(slug, {
    confirm: (o) => confirm({ ...o, danger: true }),
    toastErr: toast.err,
    toastInfo: toast.info,
    onOpenHistory: openHistory,
    onForced: (b) => {
      clearSlateDraft(slug, b);
      setComposerOpen(false);
    },
  });

  const sections = board?.sections;
  const topics = board?.topics ?? [];
  const rows = useMemo(() => nowRows(sections, topics), [sections, topics]);
  const warns = useMemo(() => warnRows(sections), [sections]);
  const cols = useMemo(() => columnsOf(sections), [sections]);
  const lanes = useMemo(() => lanesOf(sections, topics), [sections, topics]);
  const order = useMemo(
    () => readingOrder(sections, topics, swimlanes),
    [sections, topics, swimlanes],
  );

  /// Scroll a seq into view and flash it — the `post:#n` chip, the
  /// `(was #n)` link and `?post=` all land here, so "go to a card"
  /// has exactly one implementation. `prefers-reduced-motion` disables the
  /// flash (it is decoration; the scroll is the actual affordance).
  const jumpToSeq = useCallback((seq: number, behavior: ScrollBehavior = "smooth") => {
    const el = document.getElementById(`slate-post-${seq}`);
    el?.scrollIntoView({ block: "center", behavior });
    const reduce =
      typeof window.matchMedia === "function" &&
      window.matchMedia("(prefers-reduced-motion: reduce)").matches;
    if (reduce) return;
    if (flashTimer.current) clearTimeout(flashTimer.current);
    setFlashSeq(seq);
    flashTimer.current = setTimeout(() => setFlashSeq(null), 1200);
  }, []);

  useEffect(
    () => () => {
      if (flashTimer.current) clearTimeout(flashTimer.current);
    },
    [],
  );

  const openComposer = useCallback((s?: ComposerSeed) => {
    setSeed(s);
    setComposerOpen(true);
  }, []);

  // ── ?post= ─────────────────────────────────────────────────────────────
  // Where is post `target`: on the board, among the aged posts the board
  // folds (read them, then unfold), or nowhere (read the one post).
  const onBoard = (seq: number) => order.some((c) => c.seq === seq);
  const drawn = target !== null && !!board && onBoard(target);
  const mayBeFolded = target !== null && !!board && !drawn && !older && folded !== "";
  const peek = useSlateBoard(mayBeFolded ? slug : "", topic ?? undefined, true);
  const inPeek = (seq: number | null) =>
    seq !== null &&
    mayBeFolded &&
    !!peek.board &&
    readingOrder(peek.board.sections, peek.board.topics).some((c) => c.seq === seq);
  const missed = target !== null && !!board && !drawn && (arriving || seenHere !== target);
  const askOne =
    missed && !inPeek(target) && (!mayBeFolded || !!peek.board || !!peek.error);
  const one = useQuery({
    // Under the slate's own prefix, so `slate.updated` reads it again.
    queryKey: [...slateKey(slug), "post", target],
    queryFn: ({ signal }) => fetchSlatePostDetail(slug, target!, signal),
    staleTime: Infinity,
    enabled: askOne,
  });
  // After a rotation an old number names the carried copy.
  const carried = askOne && one.data && one.data.post.seq !== target ? one.data.post.seq : null;
  const shownSeq = drawn ? target : carried !== null && onBoard(carried) ? carried : null;
  // The carried copy ages and folds like any other post.
  const foldedAway = shownSeq === null && (inPeek(target) || inPeek(carried));
  const cardReady =
    askOne && shownSeq === null && !foldedAway && (!!one.data || !!one.error);
  const looking = missed && shownSeq === null && !foldedAway && !cardReady;

  useEffect(() => {
    if (shownSeq !== null) setSeenHere(target);
  }, [shownSeq, target]);

  useEffect(() => {
    if (!arriving) return;
    if (foldedAway) {
      setParam("older", "1");
      return;
    }
    const markShown = () =>
      setParams(params, {
        replace: true,
        state: { ...(location.state as BoardState), postShown: target },
      });
    if (shownSeq !== null) {
      // On a phone the part that holds the post may be shut.
      const part = cols.find((c) => c.cards.some((x) => x.seq === shownSeq));
      if (part && openCols[part.id] === false) {
        setOpenCols((o) => ({ ...o, [part.id]: true }));
        return;
      }
      setCursor(shownSeq);
      jumpToSeq(shownSeq, "auto");
      document.getElementById(`slate-post-${shownSeq}`)?.focus({ preventScroll: true });
      markShown();
    } else if (cardReady) {
      // Asked for again after it left the board: now the card has to stay.
      setSeenHere(null);
      document.getElementById("slate-asked")?.scrollIntoView({ block: "center" });
      markShown();
    }
  }, [
    arriving,
    foldedAway,
    shownSeq,
    cardReady,
    cols,
    openCols,
    params,
    target,
    location.state,
    setParam,
    setParams,
    jumpToSeq,
  ]);

  // ── card actions ───────────────────────────────────────────────────────
  // Every one of them is an APPEND of one of the twelve kinds. There is no
  // second mutation route and no in-place rewrite (§4 "Surface mutation").

  const actions: SlateCardActions = useMemo(
    () => ({
      onMark: (c) =>
        void post(
          { kind: "mark", line: `mark #${c.seq}`, re: c.seq, prov: SPA_PROV },
          { targetKind: c.kind, holder: c.who.tag },
        ),
      onDrop: async (c, opts) => {
        // A LOCAL courtesy, not the daemon's rule. The daemon only refuses a
        // drop when the acting origin is NOT human (rules matrix "Drop and
        // edit friction"), and every SPA post is human — so nothing here
        // would ever 409. We still ask before stepping on a live agent's
        // coordination post, because "you can" is not "you meant to". The
        // 409 handler in `useSlatePost` covers the daemon's own refusal for
        // the cases this prompt cannot predict. The phone's More sheet has
        // already asked (one folded prompt), so it passes `confirmed`.
        if (!opts?.confirmed && liveCoordinationHolder(c)) {
          const ok = await confirm({
            title: "Drop anyway?",
            body: `${c.who.tag} is live and holds this ${c.kind}. Drop anyway?`,
            confirmLabel: "Drop anyway",
            danger: true,
          });
          if (!ok) return;
        }
        await post(
          { kind: "drop", line: `drop #${c.seq}`, re: c.seq, prov: SPA_PROV },
          { targetKind: c.kind, holder: c.who.tag },
        );
      },
      onEdit: (c) =>
        openComposer({
          kind: c.kind,
          line: c.line,
          body: c.body ?? "",
          topic: c.topic,
          subject: c.subject,
          refs: (c.refs ?? []).map((r) => r.raw),
          supersedes: c.seq,
          to: c.to,
        }),
      onPin: (c, pin) =>
        void post(
          {
            kind: "mark",
            line: `${pin ? "pin" : "unpin"} #${c.seq}`,
            re: c.seq,
            pin,
            prov: SPA_PROV,
          },
          { targetKind: c.kind, holder: c.who.tag },
        ),
      onDone: (c) =>
        void post(
          { kind: "done", line: `done #${c.seq}`, re: c.seq, prov: SPA_PROV },
          { targetKind: c.kind, holder: c.who.tag },
        ),
      onAnswer: (c) =>
        openComposer({ kind: "answer", re: c.seq, reLine: c.line, topic: c.topic }),
      // `take #n` on an open hand copies the hand's subject and sets `re`;
      // the hand then renders acknowledged (rules matrix "`take #n` on a
      // hand"). The subject is prefilled from the hand, not invented here.
      onTake: (c) =>
        openComposer({
          kind: "take",
          line: c.line,
          subject: c.subject ?? c.line,
          topic: c.topic,
          re: c.seq,
        }),
      onJumpToSeq: (seq) => jumpToSeq(seq),
      onOpenHistoryAt: (seq) => {
        openHistory();
        setFlashSeq(seq);
      },
    }),
    [post, openComposer, jumpToSeq, openHistory, confirm],
  );

  // ── keyboard (doc-scoped, this route's own listener) ───────────────────
  const cardAt = useCallback(
    (seq: number | null): SlateBoardCard | null =>
      seq === null ? null : (order.find((c) => c.seq === seq) ?? null),
    [order],
  );

  useEffect(() => {
    function onKey(e: KeyboardEvent) {
      if (e.metaKey || e.ctrlKey || e.altKey) return;
      if (isEditableTarget(e.target)) return;
      if (composerOpen || historyOpen || isOverlayOpen()) return;
      const cur = cardAt(cursor);
      switch (e.key) {
        case "j":
        case "k": {
          const next = moveCursor(order, cursor, e.key === "j" ? 1 : -1);
          setCursor(next);
          if (next !== null) {
            const el = document.getElementById(`slate-post-${next}`);
            el?.focus({ preventScroll: true });
            el?.scrollIntoView({ block: "nearest" });
          }
          e.preventDefault();
          return;
        }
        case "Enter":
          // On a button or a link Enter is that control's own key.
          if (e.target instanceof Element && e.target.closest("button, a[href], select, summary")) return;
          if (cur) {
            document
              .querySelector<HTMLButtonElement>(
                `#slate-post-${cur.seq} .slate-card__bodytoggle`,
              )
              ?.click();
            e.preventDefault();
          }
          return;
        case "m":
          if (cur) {
            actions.onMark?.(cur);
            e.preventDefault();
          }
          return;
        case "x":
          if (cur) {
            void actions.onDrop?.(cur);
            e.preventDefault();
          }
          return;
        case "e":
          if (cur && !isMobile) {
            actions.onEdit?.(cur);
            e.preventDefault();
          }
          return;
        case "p":
          if (cur && !isMobile && isOperator) {
            actions.onPin?.(cur, !cur.pinned);
            e.preventDefault();
          }
          return;
        case "c":
          openComposer(undefined);
          e.preventDefault();
          return;
        case "t":
          document
            .querySelector<HTMLButtonElement>(".slate-now__topics .slate-topic")
            ?.focus();
          e.preventDefault();
          return;
        case "h":
          openHistory();
          e.preventDefault();
          return;
        default:
      }
    }
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [
    order,
    cursor,
    cardAt,
    actions,
    openComposer,
    openHistory,
    composerOpen,
    historyOpen,
    isMobile,
    isOperator,
  ]);

  const columnProps = {
    codeUrl,
    kb: activeKb,
    // SL7f (v0.42 amendment) — a slate slug IS the kb-code repo name by
    // design (D29/SL7e), so the board sends it as the caption query's
    // `?repo=` unconditionally: the ONLY way a multi-repo kb-code can
    // answer at all, and never retried without it on a 400.
    repo: slug,
    mobile: isMobile,
    isOperator,
    focusedSeq: cursor,
    flashSeq,
    actions,
  };

  const empty = cols.filter((c) => c.cards.length === 0);

  return (
    <div className={`slate-board${isMobile ? " slate-board--mobile" : ""}`}>
      <NowBand
        slug={slug}
        rows={rows}
        warns={warns}
        ready={board !== undefined}
        focusedSeq={cursor}
        topics={topics}
        activeTopic={topic}
        onPickTopic={(t) => setParam("topic", t)}
        onCompose={() => openComposer(undefined)}
        onOpenHistory={openHistory}
        swimlanes={isMobile ? undefined : swimlanes}
        onToggleSwimlanes={isMobile ? undefined : () => setSwimlanes((v) => !v)}
        mobile={isMobile}
        back={backTo(state?.from)}
      />

      {looking && <LoadingRows rows={1} rowHeight="96px" label={`Looking for post ${target}`} />}
      {cardReady && (
        <PostCard
          seq={target!}
          detail={one.data}
          topic={topic}
          olderUnread={mayBeFolded && !peek.board}
          missing={one.error instanceof SlateApiError && one.error.status === 404}
          error={one.error ? String(one.error) : null}
          onRetry={() => void one.refetch()}
          onOpen={(seq) => setParam("post", String(seq))}
        />
      )}

      {error && (
        <div className="slate-board__error" role="alert">
          {board
            ? "The board could not be read again, so what is shown may be old."
            : isNoBoard(error)
              ? `There is no board named ${slug}. A project gets one with its first post.`
              : `Couldn’t load ${slug}: ${boardError(error)}`}{" "}
          <button type="button" className="slate-board__retry" onClick={retry}>
            Try again
          </button>
        </div>
      )}
      {loading && <LoadingRows rows={4} rowHeight="96px" label="Loading the board" />}

      {board && !swimlanes && (
        <div className="slate-board__cols">
          {cols.filter((c) => c.cards.length > 0).map((c) => (
            <SlateColumn
              key={c.id}
              id={c.id}
              name={c.name}
              cards={c.cards}
              open={openCols[c.id] !== false}
              onToggle={() =>
                setOpenCols((o) => ({ ...o, [c.id]: o[c.id] === false }))
              }
              {...columnProps}
            />
          ))}
        </div>
      )}

      {board && !swimlanes && (
        <EmptyColumns
          names={empty.map((c) => c.name.toLowerCase())}
          all={empty.length === cols.length}
        />
      )}

      {board && (folded || older) && (
        <p className="slate-board__folded">
          {older ? "Showing older posts. " : `${folded} folded. `}
          <button
            type="button"
            className="slate-board__folded-btn"
            onClick={() => setParam("older", older ? null : "1")}
          >
            {older ? "Fold them again" : "Show them"}
          </button>
        </p>
      )}

      {board && swimlanes && (
        <div className="slate-board__lanes">
          {lanes.map((lane) => (
            <section
              key={lane.topic ?? "__general"}
              className="slate-lane"
              aria-label={`Lane ${lane.label}`}
            >
              <h2 className="slate-lane__head">
                <span className="slate-lane__name">{lane.label}</span>
                <span className="slate-lane__count">{lane.total}</span>
              </h2>
              <div className="slate-board__cols">
                {lane.columns.map((c) => (
                  <SlateColumn
                    key={c.id}
                    id={`${lane.topic ?? "general"}-${c.id}`}
                    name={`${c.name} — ${lane.label}`}
                    cards={c.cards}
                    {...columnProps}
                  />
                ))}
              </div>
            </section>
          ))}
        </div>
      )}

      <SlateComposer
        slug={slug}
        open={composerOpen}
        seed={seed}
        topics={topics}
        mobile={isMobile}
        onClose={() => setComposerOpen(false)}
        onSubmit={(b) => post(b)}
      />

      <HistoryDrawer
        open={historyOpen}
        rows={history.rows}
        loading={history.loading}
        error={history.error && boardError(history.error)}
        onRetry={history.retry}
        onClose={closeHistory}
        mobile={isMobile}
        flashSeq={flashSeq}
      />
    </div>
  );
}
