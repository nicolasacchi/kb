// T18 — the phone Drive dock: everything below the Watch grid that gets
// text and keys INTO the session. Choice bar (only while the session is
// blocked), the guard line, quick replies, key bar and composer, top to bottom.
// PHUI-TERM: it has no head row. "Fit to phone" and "Release grid" are rows of the
// More sheet (the dock registers them in `moreActions.ts`), and Type directly is
// the key bar's pinned-left key.
//
// ONE grid per session: watching, the composer and the soft keyboard never
// resize the pty. The Fit button calls take-size (the shared helper in
// `../takeGrid.ts`: the web outranks a local attach, so it asks only for an
// owner of any other class), Release gives the grid back, and between the two
// the fit is kept (`useKeptFit.ts`).

import { useEffect, useMemo, useRef, useState, type MutableRefObject } from "react";
import { flushSync } from "react-dom";
import { useQueryClient } from "@tanstack/react-query";
import { useConfirm } from "../../components/ConfirmProvider";
import type { TermRow } from "../../api/terms";
import { isHeldTerm } from "../useTerms";
import { useLiveSessions } from "../../hooks/useLiveSessions";
import { AttachStatus } from "../attach/AttachStatus";
import { dismissJustAttached } from "../files/justAttachedStore";
import { AGENT_ASKS, agentAsks, attachFiles, filesLabel, namePasted, writtenSentence } from "../attach/attach";
import { tellOnce } from "../inputLine";
import { tellQuotePlace } from "../quote/quotePlace";
import { toast } from "../../lib/toast";
import { ChoiceBar } from "./ChoiceBar";
import { readClipboard } from "./clipboardRead";
import { Composer, type ComposerHandle } from "./Composer";
import { DriveError, sendText, type Drive } from "./driveApi";
import { trustedOwner, webOwns } from "../gridOwner";
import { releaseGrid, takeGrid, type GridCtx } from "../takeGrid";
import { dropFit, keepFit, useKept } from "./fitKept";
import { fitDims, type PhoneMeasure } from "./fitPhone";
import { keyboardOpen } from "./keyboardOpen";
import { useKeptFit, type FitView } from "./useKeptFit";
import { useDirectInput } from "./directInput";
import { KeyBar } from "./KeyBar";
import { LongMessageSheet } from "./LongMessageSheet";
import { useRegisterGridActions } from "./moreActions";
import { LANDSCAPE_PHONE_QUERY } from "./queries";
import { useLandscapePhone } from "./useLandscapePhone";
import { useHoldUntilDone } from "../prompts/whenDone";
import { KeepsColours } from "../KeepsColours";
import { SwitchedWay } from "../SwitchedWay";
import { WayStartLine } from "../ways/WayStartLine";
import { WhenDoneBar } from "../prompts/WhenDoneBar";
import "./drive.css";

export { LANDSCAPE_PHONE_QUERY };

/** How long the guard line holds a key's answer while direct typing is on (no composer to keep it). */
export const GUARD_LINE_MS = 5000;

const FIT_COPY = { title: "Fit the terminal to this phone?", confirmLabel: "Fit to phone" };
/** Two fingers zoomed the whole page (somewhere else: not in here): no grid can undo that. */
const PAGE_ZOOMED = "The page is zoomed in: pinch on the title bar to see every column.";
const pageZoomed = (): boolean => (typeof window === "undefined" ? 1 : (window.visualViewport?.scale ?? 1)) > 1.01;

const TERMS_QUERY = ["terms"] as const;
const gridKey = (g: { cols: number; rows: number }): string => `${g.cols}x${g.rows}`;

export interface DriveDockProps {
  termId: string;
  harness: string;
  /** The viewer id the tap's `hello` frame named for this panel (null from an older tap). */
  viewer: string | null;
  /** The terminal's list row (`bracket_paste_flag`, `grid_owner`, `session_id`), if loaded. */
  row: TermRow | undefined;
  /** The live session grid (the chip names it with its owner); null before the profile. */
  grid?: { cols: number; rows: number } | null;
  /** Measure the visible Watch area and one cell; null when not measurable yet. */
  measure: () => PhoneMeasure | null;
  /** The view that is measured; a fit is kept by its changes. Absent: a fit is not kept by taking the grid again. */
  view?: FitView | undefined;
  /** The operator typed, sent, answered or fitted (the client half of the OSC 52 typing clock). */
  onTyped?: () => void;
  /**
   * The owner the runner last named in a take/release answer, when it is newer than
   * the list row (`{owner: null}` = released). Absent: the row's `grid_owner` rules.
   */
  ownerHint?: { owner: string | null } | null;
  /** Report the runner's answer to a take/release up to the panel that owns the hint. */
  onOwner?: (owner: string | null) => void;
  /**
   * BPHONE: false while the stream is not live (reconnecting, ended, ...). The chip then says the
   * size only (`data-owner="unknown"`) and Release is not offered: nobody can vouch for an owner.
   */
  ownerKnown?: boolean;
  /** ATTACH: where the panel hands over files that were pasted into the grid's own input. */
  attachRef?: MutableRefObject<((files: File[]) => void) | null>;
}

export function DriveDock(props: DriveDockProps) {
  const { termId, harness, viewer, row, measure, view, onTyped, ownerHint, onOwner, grid: liveGrid = null, ownerKnown = true, attachRef } = props;
  const confirm = useConfirm();
  const queryClient = useQueryClient();
  const { rows: live } = useLiveSessions();
  const [caption, setCaption] = useState<string | null>(null);
  const [fitting, setFitting] = useState(false);
  // POLISH2: in a landscape phone the quick replies join the key row.
  const landscape = useLandscapePhone();
  // PHIN3: non-null exactly while the proxy is effective in PhoneTerminal (pref on, live sendInput, Watch).
  const direct = useDirectInput();
  const directEffective = direct !== null;
  const [longOpen, setLongOpen] = useState(false);
  // A send closes the sheet one render LATER than the Composer's own state update, so its unmount
  // flush sees the emptied draft (closing in the same tick would write the sent text back).
  const [longClosing, setLongClosing] = useState(false);
  useEffect(() => {
    if (!longClosing) return;
    setLongClosing(false);
    setLongOpen(false);
  }, [longClosing]);
  useEffect(() => {
    if (!directEffective) setLongOpen(false);
  }, [directEffective]);
  // PHONEMIN2: while the Long sheet is open, the room between the sheet's anchor (just above the key bar) and the visual
  // viewport's top bounds its height (CSS reads --kb-drive-long-room), so the soft keyboard in a short landscape
  // viewport never pushes the sheet's head above the visible area.
  const dockRef = useRef<HTMLDivElement | null>(null);
  const sheetOpen = directEffective && longOpen;
  useEffect(() => {
    const el = dockRef.current;
    if (!sheetOpen || !el) return;
    const vv = typeof window === "undefined" ? undefined : window.visualViewport;
    const measure = (): void => {
      // The sheet is anchored to its host (in flow, just above the key bar), not to the dock's own top.
      const anchor = el.querySelector<HTMLElement>(".kb-drive__long-host") ?? el;
      const room = Math.floor(anchor.getBoundingClientRect().top - (vv?.offsetTop ?? 0));
      el.style.setProperty("--kb-drive-long-room", `${Math.max(0, room)}px`);
    };
    measure();
    vv?.addEventListener("resize", measure);
    vv?.addEventListener("scroll", measure);
    window.addEventListener("resize", measure);
    const ro = typeof ResizeObserver === "undefined" ? undefined : new ResizeObserver(measure);
    ro?.observe(el);
    return () => {
      vv?.removeEventListener("resize", measure);
      vv?.removeEventListener("scroll", measure);
      window.removeEventListener("resize", measure);
      ro?.disconnect();
      el.style.removeProperty("--kb-drive-long-room");
    };
  }, [sheetOpen]);
  // The landscape key bar's reply host, and the portrait slots above the key bar (replies, guard line).
  // Direct typing has no composer to hold a key's answer: the dock shows it for a few seconds, then lets go.
  // An accepted fit's own line ("Grid set to 57x50.") lets go the same way with the composer too: the line is
  // in flow above the keys, so while it shows the view is one line shorter than the one the grid was just
  // fitted to. A refusal stays, as every other answer of the composer does.
  const said = useRef<string | null>(null);
  const [fitLine, setFitLine] = useState<string | null>(null);
  useEffect(() => {
    if (caption === null || !(directEffective || caption === fitLine)) return;
    const t = window.setTimeout(() => setCaption(null), GUARD_LINE_MS);
    return () => window.clearTimeout(t);
  }, [directEffective, caption, fitLine]);
  const [repliesHost, setRepliesHost] = useState<HTMLElement | null>(null);
  const [repliesSlot, setRepliesSlot] = useState<HTMLElement | null>(null);
  const [guardSlot, setGuardSlot] = useState<HTMLElement | null>(null);

  const drive = useMemo<Drive>(() => ({ termId, harness, viewer, confirm }), [termId, harness, viewer, confirm]);
  const liveRow = live.find((r) => r.term === termId);
  const bound = (row?.session_id ?? null) !== null || liveRow !== undefined;
  const blocked = liveRow?.blocked === true;
  const hold = useHoldUntilDone({ termId, harness, cwd: row?.cwd, project: row?.project_slug, live: liveRow, bracketPaste: row?.bracket_paste_flag ?? null });
  // The owner the runner/list can vouch for; unknown (undefined) while the row is
  // behind the live grid. Release needs a vouched web owner; the chip says "checking".
  const vouched: string | null | undefined = ownerHint ? ownerHint.owner : trustedOwner(row, liveGrid);

  // The grid this dock's last accepted take set, with the owner the runner named for it: `then` is the live
  // grid when the take was accepted, `shown` says the live grid has been the take's since. Forgotten once the
  // live grid is neither (somebody else resized the session: a grid of the same size later is not ours) and
  // while the stream is not live.
  const mine = useRef<{ termId: string; grid: string; size: { cols: number; rows: number }; then: string; shown: boolean; owner: string | null | undefined } | null>(null);
  const liveKey = liveGrid ? gridKey(liveGrid) : "";
  const liveKeyRef = useRef(liveKey);
  useEffect(() => {
    liveKeyRef.current = liveKey;
    const m = mine.current;
    if (m === null) return;
    if (m.termId !== termId || !ownerKnown) mine.current = null;
    else if (liveKey === m.grid) m.shown = true;
    else if (m.shown || liveKey !== m.then) mine.current = null;
  }, [termId, liveKey, ownerKnown]);

  const grid: GridCtx = {
    drive,
    owner: vouched,
    say: (message) => {
      said.current = message;
      setCaption(message);
    },
    sized: (set) => {
      const key = gridKey(set);
      const then = liveKeyRef.current;
      mine.current = { termId, grid: key, size: set, then, shown: then === key, owner: undefined };
    },
    owned: (owner) => {
      if (mine.current) mine.current.owner = owner;
      onOwner?.(owner);
    },
    refresh: () => void queryClient.invalidateQueries({ queryKey: ["terms"] }),
  };

  // Our own take is the grid until the stream has followed it.
  const taken = mine.current;
  const ahead = taken !== null && taken.termId === termId && !taken.shown && taken.then === liveKey ? taken.size : null;
  const kept = useKept(termId);
  const fitAfresh = useKeptFit({
    termId,
    kept,
    live: ownerKnown,
    grid: ahead ?? liveGrid,
    view,
    owner: vouched,
    measure,
    readOwner: async () => {
      const since = Date.now();
      await queryClient.refetchQueries({ queryKey: TERMS_QUERY }, { cancelRefetch: false });
      if ((queryClient.getQueryState(TERMS_QUERY)?.dataUpdatedAt ?? 0) < since || isHeldTerm(queryClient, termId)) return undefined;
      return trustedOwner(queryClient.getQueryData<TermRow[]>(TERMS_QUERY)?.find((r) => r.id === termId), liveGrid);
    },
    take: async (dims, owner, fit) => {
      const ok = await takeGrid({ ...grid, owner }, dims, FIT_COPY, { current: liveGrid, follow: true });
      if (ok && fit) keepFit(termId, fit);
      return ok;
    },
  });

  // The shared take helper owns the ruling (no confirm for a free, web or
  // local-attach owner; one for any other class and for an unknown owner)
  // and says every outcome.
  const fit = async (): Promise<void> => {
    // The view is measured as it is at rest: without the line of an earlier answer and the
    // one of the picture that was just attached, which are about to go.
    flushSync(() => {
      setCaption(null);
      dismissJustAttached(termId);
    });
    const box = measure();
    const dims = fitDims(box);
    if (dims === null) {
      setCaption("Cannot measure the screen yet.");
      return;
    }
    setFitting(true);
    try {
      // The list row is behind the grid of our own take for a moment: the runner's answer to that take holds.
      const owner = vouched === undefined && mine.current?.shown ? mine.current.owner : vouched;
      if (await takeGrid({ ...grid, owner }, dims, FIT_COPY)) {
        fitAfresh();
        // With the keyboard up the height is not the view's own: the one that is known for this width stays.
        if (box) keepFit(termId, { width: box.visibleWidth, height: Math.max(box.visibleHeight, keyboardOpen() && kept?.width === box.visibleWidth ? kept.height : 0) });
        if (pageZoomed()) setCaption(PAGE_ZOOMED);
        else setFitLine(said.current);
        onTyped?.();
      }
    } finally {
      setFitting(false);
    }
  };

  const release = async (): Promise<void> => {
    setFitting(true);
    setCaption(null);
    try {
      if (await releaseGrid(grid)) dropFit(termId);
    } finally {
      setFitting(false);
    }
  };

  // PHUI-TERM: the More sheet's Fit to phone / Release grid rows run the very same handlers; Release is
  // offered only while the web owns the grid and the owner is known (the old head row's rule).
  const canRelease = ownerKnown && webOwns(vouched);
  useRegisterGridActions(
    () => void fit(),
    canRelease ? () => void release() : null,
    fitting,
  );

  // ATTACH: files that do not come through the composer (its paperclip and its paste are out of sight while typing
  // goes straight into the terminal). The caption line says when they are on the prompt.
  const composerRef = useRef<ComposerHandle | null>(null);
  const onPage = useRef(true);
  useEffect(() => {
    onPage.current = true;
    return () => {
      onPage.current = false;
    };
  }, []);
  const attach = (files: File[]): void => {
    void attachFiles(termId, files, { harness, viewer, qc: queryClient }).then(({ written }) => {
      if (written.length === 0) return;
      const said = writtenSentence(harness, written);
      if (!onPage.current) {
        toast.ok(said);
        return;
      }
      // The Long message may be open by now: its next message takes the files along.
      composerRef.current?.attached(filesLabel(written), written.length);
      setCaption(said);
      onTyped?.();
    });
  };
  useEffect(() => {
    if (!attachRef) return;
    attachRef.current = attach;
    return () => {
      attachRef.current = null;
    };
  });
  // A quote goes into the message while its field is on the page; else on the prompt, where the typed-line mirror
  // counts it as it counts a paste.
  const afterQuote = useRef<(text: string) => void>(() => {});
  afterQuote.current = (text) => {
    if (!/[\r\n]/.test(text)) direct?.line.feed(text);
    onTyped?.();
  };
  useEffect(() => tellQuotePlace(termId, { field: () => composerRef.current, wrote: (text) => afterQuote.current(text) }), [termId]);
  const fileRef = useRef<HTMLInputElement | null>(null);
  // The clipboard could not be read: its text or picture is pasted into the message by hand.
  const [byHand, setByHand] = useState(0);
  useEffect(() => {
    if (byHand > 0) composerRef.current?.focus();
  }, [byHand]);
  const pasteKey = async (): Promise<void> => {
    setCaption(null);
    const got = await readClipboard();
    if (got === null) {
      setLongOpen(true);
      setByHand((n) => n + 1);
      setCaption("Paste here");
      return;
    }
    if (got.files.length > 0) return attach(namePasted(got.files));
    if (got.text === "") return setCaption("There is nothing to paste.");
    // A question form would take the text as its answer, or drop it.
    if (await agentAsks(queryClient, termId)) return setCaption(`${AGENT_ASKS} Nothing was pasted.`);
    try {
      const r = await sendText(drive, got.text, { enter: false, toPrompt: true });
      if (r.kind !== "sent") return;
      // The typed-line mirror counts it, so that the Enter after a pasted `/bg` still asks.
      if (!/[\r\n]/.test(got.text)) direct?.line.feed(got.text);
      onTyped?.();
    } catch (e) {
      if (tellOnce(e)) toast.err(e instanceof DriveError ? e.detail : "Could not reach the terminal");
    }
  };

  // The ONE Composer element: inline with direct typing off (or not effective), the Long message sheet's body otherwise.
  const composer = (host: HTMLElement | null, typed: (() => void) | undefined, sent?: () => void) => (
    <Composer
      drive={drive}
      bracketPaste={row?.bracket_paste_flag ?? null}
      blocked={blocked}
      bound={bound}
      caption={caption}
      onCaption={setCaption}
      onTyped={typed}
      {...(sent ? { onSent: sent } : {})}
      repliesHost={host}
      repliesInKeys={landscape}
      guardHost={host === null || landscape ? null : guardSlot}
      hold={hold}
      handleRef={composerRef}
    />
  );

  return (
    <div className="kb-drive" data-testid="kb-drive" ref={dockRef}>
      {/* PHONEMIN: a landscape phone has no room for a Fit row, so Fit has its own control there. Always
          rendered, shown only by the landscape block of drive.css; it runs the same `fit()` and never
          takes focus (the soft keyboard and the proxy keep theirs). */}
      <button
        type="button"
        tabIndex={-1}
        className="kb-drive__key kb-drive__fit-land"
        data-testid="kb-drive-fit-land"
        disabled={fitting}
        onPointerDown={(e) => e.preventDefault()}
        onMouseDown={(e) => e.preventDefault()}
        onClick={() => void fit()}
      >
        Fit to phone
      </button>
      <ChoiceBar drive={drive} onTyped={onTyped} />
      <WhenDoneBar termId={termId} count={row?.when_done} goOn={row?.go_on} place="foot" />
      <KeepsColours term={row} place="foot" />
      <SwitchedWay term={row} place="foot" />
      <WayStartLine term={row} place="foot" />
      <AttachStatus termId={termId} inFlow asks={blocked} />
      <div className="kb-drive__guard-slot" ref={setGuardSlot} />
      {directEffective && !longOpen && caption !== null ? (
        // Direct typing has no composer to show a key's answer ("hold Ctrl-C", a refused Enter): the dock does.
        <div className="kb-drive__caption" data-testid="kb-drive-caption" role="status">
          {caption}
        </div>
      ) : null}
      <div className="kb-drive__replies-slot" ref={setRepliesSlot} />
      {directEffective && longOpen ? (
        <div className="kb-drive__long-host">
          <LongMessageSheet onClose={() => setLongOpen(false)}>
            {composer(
              null,
              onTyped,
              // Only a SEND closes the sheet; an attach keeps it open (its path joins the draft context).
              () => setLongClosing(true),
            )}
          </LongMessageSheet>
        </div>
      ) : null}
      <KeyBar
        drive={drive}
        onCaption={setCaption}
        onTyped={onTyped}
        repliesRef={setRepliesHost}
        onLong={directEffective ? () => setLongOpen((o) => !o) : undefined}
        onAttach={() => fileRef.current?.click()}
        onPaste={() => void pasteKey()}
      />
      {directEffective ? (
        <input
          ref={fileRef}
          type="file"
          multiple
          hidden
          data-testid="kb-drive-key-file"
          onChange={(e) => {
            const picked = Array.from(e.target.files ?? []);
            e.target.value = "";
            if (picked.length > 0) attach(picked);
          }}
        />
      ) : null}
      {directEffective ? null : composer(landscape ? repliesHost : repliesSlot, onTyped)}
    </div>
  );
}
