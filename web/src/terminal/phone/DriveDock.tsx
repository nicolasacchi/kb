// T18 — the phone Drive dock: everything below the Watch grid that gets
// text and keys INTO the session. Choice bar (only while the session is
// blocked), key bar, composer, and the explicit "Fit to phone".
//
// ONE grid per session: watching, the composer and the soft keyboard never
// resize the pty. Only the Fit button calls take-size (the shared helper in
// `../takeGrid.ts`: the web outranks a local attach, so it asks only for an
// owner of any other class), and Release gives the grid back.

import { useEffect, useMemo, useRef, useState } from "react";
import { useQueryClient } from "@tanstack/react-query";
import { useConfirm } from "../../components/ConfirmProvider";
import type { TermRow } from "../../api/terms";
import { useLiveSessions } from "../../hooks/useLiveSessions";
import { ChoiceBar } from "./ChoiceBar";
import { Composer } from "./Composer";
import type { Drive } from "./driveApi";
import { chipText, ownerClass, trustedOwner } from "../gridOwner";
import { releaseGrid, takeGrid, type GridCtx } from "../takeGrid";
import { fitDims, type PhoneMeasure } from "./fitPhone";
import { DirectHint } from "./DirectHint";
import { useDirectInput } from "./directInput";
import { KeyBar } from "./KeyBar";
import { LongMessageSheet } from "./LongMessageSheet";
import { usePhoneDirectPref } from "./phoneDirectPref";
import { LANDSCAPE_PHONE_QUERY } from "./queries";
import { useLandscapePhone } from "./useLandscapePhone";
import "./drive.css";

export { LANDSCAPE_PHONE_QUERY };

export interface DriveDockProps {
  termId: string;
  harness: string;
  /** The viewer id the tap's `hello` frame named for this panel (null from an older tap). */
  viewer: string | null;
  /** The terminal's list row (`bracket_paste_flag`, `grid_owner`, `session_id`), if loaded. */
  row: TermRow | undefined;
  /** The live session grid (the chip names it with its owner); null before the profile. */
  grid?: { cols: number; rows: number } | null;
  /** Full screen: the grid-controls row folds away; keys and composer stay. */
  compact?: boolean;
  /** Measure the visible Watch area and one cell; null when not measurable yet. */
  measure: () => PhoneMeasure | null;
  /**
   * The operator typed (the client half of the OSC 52 typing clock). CVTYPE: `submit` is true only when
   * the call SENT a line (composer Send with Enter, a REST Enter, a choice pick); typing and Fit to phone
   * leave it absent, and only a submit closes the Conversation view.
   */
  onTyped?: (submit?: boolean) => void;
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
}

export function DriveDock(props: DriveDockProps) {
  const { termId, harness, viewer, row, measure, onTyped, ownerHint, onOwner, grid: liveGrid = null, compact = false, ownerKnown = true } = props;
  const confirm = useConfirm();
  const queryClient = useQueryClient();
  const { rows: live } = useLiveSessions();
  const [caption, setCaption] = useState<string | null>(null);
  const [fitting, setFitting] = useState(false);
  // POLISH2: in a landscape phone the quick replies join the key row.
  const landscape = useLandscapePhone();
  const [directOn, setDirectOn] = usePhoneDirectPref();
  // PHIN3: non-null exactly while the proxy is effective in PhoneTerminal (pref on, live sendInput, Watch).
  const directEffective = useDirectInput() !== null;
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
  const [repliesHost, setRepliesHost] = useState<HTMLElement | null>(null);

  const drive = useMemo<Drive>(() => ({ termId, harness, viewer, confirm }), [termId, harness, viewer, confirm]);
  const liveRow = live.find((r) => r.term === termId);
  const bound = (row?.session_id ?? null) !== null || liveRow !== undefined;
  const blocked = liveRow?.blocked === true;
  // The owner the runner/list can vouch for; unknown (undefined) while the row is
  // behind the live grid. Release needs a vouched web owner; the chip says "checking".
  const vouched: string | null | undefined = ownerHint ? ownerHint.owner : liveGrid ? trustedOwner(row, liveGrid) : (row?.grid_owner ?? null);
  const owner = vouched ?? null;

  const grid = useMemo<GridCtx>(
    () => ({
      drive,
      owner,
      say: setCaption,
      owned: onOwner,
      refresh: () => void queryClient.invalidateQueries({ queryKey: ["terms"] }),
    }),
    [drive, owner, onOwner, queryClient],
  );

  // The shared take helper owns the ruling (no confirm for a free, web or
  // local-attach owner; one for any other class) and says every outcome.
  const fit = async (): Promise<void> => {
    const dims = fitDims(measure());
    if (dims === null) {
      setCaption("Cannot measure the screen yet.");
      return;
    }
    setFitting(true);
    setCaption(null);
    try {
      if (await takeGrid(grid, dims, { title: "Fit the terminal to this phone?", confirmLabel: "Fit to phone" })) onTyped?.();
    } finally {
      setFitting(false);
    }
  };

  const release = async (): Promise<void> => {
    setFitting(true);
    setCaption(null);
    try {
      await releaseGrid(grid);
    } finally {
      setFitting(false);
    }
  };

  // PHINPREF: the direct-typing switch rides the dock's first row (never a row of its own in portrait).
  // PHONEMIN2: three honest states. Pref on but not effective (no live sendInput, or not Watch) means the
  // inline composer is what shows, so the label says direct typing is paused instead of "Use composer".
  const directPaused = directOn && !directEffective;
  const directToggle = (
    <button
      type="button"
      tabIndex={-1}
      className="kb-drive__key kb-drive__direct-toggle"
      data-testid="kb-drive-direct-toggle"
      aria-label={
        directPaused
          ? "Direct typing is on but not available now. Tap to use the composer"
          : directOn
            ? "Use the message composer"
            : "Type directly in the terminal"
      }
      aria-pressed={directOn && directEffective}
      data-direct={directPaused ? "paused" : directOn ? "on" : "off"}
      onPointerDown={(e) => {
        // Never steals focus: the soft keyboard and the proxy keep theirs.
        e.preventDefault();
        setDirectOn(!directOn);
      }}
      onMouseDown={(e) => e.preventDefault()}
    >
      {directPaused ? "Direct paused" : directOn ? "Use composer" : "Type directly"}
    </button>
  );

  // The ONE Composer element: inline with direct typing off (or not effective), the Long message sheet's body otherwise.
  const composer = (host: HTMLElement | null, typed: ((submit?: boolean) => void) | undefined, sent?: () => void) => (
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
    />
  );

  return (
    <div className="kb-drive" data-testid="kb-drive" ref={dockRef}>
      {compact ? (
        // Full screen has no head row: the switch keeps a row of its own there (portrait only matters
        // for the head; a landscape phone floats it, see drive.css).
        <div className="kb-drive__direct">{directToggle}</div>
      ) : (
        <div className="kb-drive__head">
          <button
            type="button"
            className="kb-drive__key kb-drive__key--wide"
            data-testid="kb-drive-fit"
            disabled={fitting}
            onPointerDown={(e) => e.preventDefault()}
            onMouseDown={(e) => e.preventDefault()}
            onClick={() => void fit()}
          >
            Fit to phone
          </button>
          {ownerKnown && ownerClass(owner) === "web" ? (
            <>
              <button
                type="button"
                className="kb-drive__key kb-drive__key--wide"
                data-testid="kb-drive-release"
                disabled={fitting}
                onPointerDown={(e) => e.preventDefault()}
                onMouseDown={(e) => e.preventDefault()}
                onClick={() => void release()}
              >
                Release grid
              </button>
            </>
          ) : null}
          {liveGrid ? (
            // Unknown owner (the list row is behind the live grid, or there is none):
            // say "checking" and offer no Release until the list vouches for it.
            <span
              className="kb-drive__chip"
              data-testid="kb-drive-grid-chip"
              data-owner={!ownerKnown ? "unknown" : vouched === undefined ? "checking" : ownerClass(vouched)}
            >
              {!ownerKnown
                ? chipText(liveGrid, undefined)
                : vouched === undefined
                  ? `${liveGrid.cols}x${liveGrid.rows} · checking`
                  : chipText(liveGrid, vouched)}
            </span>
          ) : null}
          {directToggle}
        </div>
      )}
      {/* PHONEMIN: a landscape phone folds the head row away, so Fit has its own control there. Always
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
      <DirectHint />
      <ChoiceBar drive={drive} onTyped={onTyped} />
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
      />
      {directEffective ? null : composer(landscape ? repliesHost : null, onTyped)}
    </div>
  );
}
