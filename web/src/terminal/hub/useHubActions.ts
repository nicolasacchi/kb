// HUBACT — the side-effecting half of a hub row's actions. Every mutation goes
// through the existing terminal routes via api/terms (`POST /api/terms`,
// `POST /api/terms/{id}/kill`, and `PATCH /api/terms/{id}` for a label or a pin,
// see terminal/termEdits.ts); nothing here marks a row ended or removed by
// itself, the `["terms"]` refetch (SSE bridge or the invalidate below) does.

import { useCallback, useRef, useState } from "react";
import { useNavigate } from "react-router-dom";
import { useQueryClient } from "@tanstack/react-query";
import { TermsApiError, killTerm, launchTerm, type TermPrefsPatch } from "../../api/terms";
import { useConfirmOptional } from "../../components/ConfirmProvider";
import { NOT_ANSWERING_END, useEndTerm } from "../../components/TermControls";
import { launchBody } from "../../lib/termLaunch";
import { toast } from "../../lib/toast";
import { unsavedLoss } from "../../lib/unsaved";
import { moveReview } from "../changesview/reviewStore";
import { moveDrafts } from "../drafts";
import { moveSeen } from "../rail/shared/seenRows";
import { askFocus, type Press } from "../focusIntent";
import { afterStart } from "../groups/groupMoves";
import { stillRunning } from "../launches/startTerminal";
import { withLook } from "../liveLook";
import { keepsOrder } from "../order/ownOrder";
import { openTerminal, splitPage } from "../split/splitPage";
import { writeTermPrefs } from "../termEdits";
import { isKindChosen, nextKind, setTerminalKind } from "../termStyles";
import { TERMINAL_CAP_TYPE, problemDetail, rowActions } from "./hubActions";
import { termHarness, type HubRow } from "./termHub";
import { endedKind } from "../pause/pauseModel";
import { cleanLabel, setLabel, togglePin } from "./termPrefs";

export interface HubRowController {
  /** True while any action of this row is in flight (buttons disable). */
  busy: boolean;
  /** False outside a confirm host: End/Remove render nothing rather than ask nobody. */
  canEnd: boolean;
  /** `press`: the gesture. The launch takes a moment, and the operator may have moved on when it is done. */
  restart: (press: Press) => Promise<void>;
  duplicate: (press: Press) => Promise<void>;
  /** End (live row) or Remove (ended/stale row, stale reap-only): confirm first, then ONE kill. */
  end: () => Promise<void>;
  copyAttach: () => Promise<void>;
  /** Save a label (empty clears): on the runner when it keeps labels, else in this browser. */
  rename: (label: string) => void;
  pin: () => void;
}

function launchFailure(verb: string, e: unknown): void {
  const running = stillRunning(e);
  if (running !== null) {
    toast.err(running);
    return;
  }
  if (e instanceof TermsApiError && e.type === TERMINAL_CAP_TYPE) {
    // Honest, never worked around: no retry, no other terminal is touched.
    toast.err(`Terminal limit reached: ${problemDetail(e.message)}`);
    return;
  }
  toast.err(`Could not ${verb}: ${e instanceof Error ? e.message : String(e)}`);
}

/** Why a label or a pin was not saved, in words. */
function refusal(e: unknown): string {
  if (!(e instanceof TermsApiError)) return e instanceof Error ? e.message : String(e);
  if (e.status === 409) return "the terminal runner on the host is too old to keep it";
  if (e.status === 404) return "the terminal is gone";
  return problemDetail(e.message);
}

export interface HubRowOptions {
  /**
   * Restart treats the row as ended even though the polled row may still look live
   * (the ended card is only ever shown once the stream itself reported the end).
   */
  assumeEnded?: boolean;
}

export function useHubRowActions(row: HubRow, onPrefs: () => void, opts?: HubRowOptions): HubRowController {
  const navigate = useNavigate();
  const qc = useQueryClient();
  const [launching, setLaunching] = useState(false);
  const inflight = useRef(false);
  const refresh = useCallback(() => void qc.invalidateQueries({ queryKey: ["terms"] }), [qc]);
  const endTerm = useEndTerm(refresh);
  const confirm = useConfirmOptional();

  const land = useCallback(
    (id: string, harness: string, press: Press) => {
      refresh();
      // The operator may be in the other pane of the page by now: the keyboard stays there.
      const page = splitPage();
      if (page === null || page.active === row.term.id || !page.ids.includes(row.term.id)) askFocus(id, press);
      // In the place of this row's terminal, when that is one of two on the page.
      openTerminal(navigate, id, { state: { launched: { id, harness } } }, row.term.id);
    },
    [navigate, refresh, row.term.id],
  );

  const guarded = useCallback(async (fn: () => Promise<void>): Promise<void> => {
    if (inflight.current) return;
    inflight.current = true;
    setLaunching(true);
    try {
      await fn();
    } finally {
      inflight.current = false;
      setLaunching(false);
    }
  }, []);

  const duplicate = useCallback(
    (press: Press) =>
      guarded(async () => {
        if (!rowActions(row).duplicate) return;
        const { harness, cwd } = row.term;
        // `duplicate` already means a launchable harness and cwd; this narrows the nullable wire facts.
        if (harness === null || cwd === null) return;
        try {
          const body = launchBody(harness, cwd, undefined, row.term.renderer);
          // Beside the one it is a copy of. A restart needs no such word: the daemon keeps a session's place.
          if (row.group !== null) body.group = row.group;
          if (keepsOrder(row)) body.place_of = row.term.id;
          const r = await launchTerm(withLook(body));
          afterStart(r.id, body.group, r);
          land(r.id, harness, press);
        } catch (e) {
          launchFailure("duplicate", e);
        }
      }),
    [guarded, row, land],
  );

  const assumeEnded = opts?.assumeEnded === true;
  const restart = useCallback(
    (press: Press) =>
      guarded(async () => {
        const acts = rowActions(assumeEnded ? { ...row, term: { ...row.term, pane_dead: true } } : row);
        const plan = acts.restart;
        if (!plan.ok) {
          if (plan.door !== null) navigate(plan.door);
          return;
        }
        const { harness, cwd } = row.term;
        if (harness === null || cwd === null) return;
        if (acts.unanswering) {
          // Restart kills the old terminal. One that is only not answering may be alive: ask first,
          // before anything is launched, and with no host to ask, do nothing.
          const ok =
            confirm !== null &&
            (await confirm({
              title: "Restart terminal",
              body: `${NOT_ANSWERING_END} Its session is resumed in a new terminal.`,
              confirmLabel: "Restart",
            }));
          if (!ok) return;
        }
        const oldId = row.term.id;
        // A choice for it goes with it; without one it starts as the setting says, not in the old one's colours.
        const kind = nextKind(oldId);
        const chosen = isKindChosen(oldId);
        let newId: string;
        try {
          const body = launchBody(harness, cwd, plan.sid, row.term.renderer);
          // The one that does not answer may still have the session, and the person said to go on without it.
          if (acts.unanswering) body.second_copy = true;
          const r = await launchTerm(withLook(body, kind));
          newId = r.id;
          afterStart(newId, row.group ?? undefined, r);
        } catch (e) {
          launchFailure("restart", e);
          return;
        }
        // The new terminal inherits the label and the pin before we leave the page, each from
        // where the old one's is kept.
        const localLabel = row.term.label === undefined;
        const localPin = row.term.pinned === undefined;
        const patch: TermPrefsPatch = {};
        if (row.label !== null) {
          if (localLabel) setLabel(newId, row.label);
          else patch.label = row.label;
        }
        if (row.pinned) {
          if (localPin) togglePin(newId);
          else patch.pinned = true;
        }
        if (patch.label !== undefined || patch.pinned !== undefined) {
          writeTermPrefs(qc, newId, patch).catch((e: unknown) =>
            toast.err(`The new terminal did not get the old one's label and pin: ${refusal(e)}`),
          );
        }
        if (chosen) setTerminalKind(newId, kind);
        // The panel's unsent text goes with them.
        moveDrafts(oldId, newId);
        moveSeen(oldId, newId);
        moveReview(oldId, newId);
        land(newId, harness, press);
        try {
          await killTerm(oldId, undefined, { reapOnly: row.term.stale === true });
          // Only once the old row is really gone does it give up its prefs.
          if (localLabel && row.label !== null) setLabel(oldId, null);
          if (localPin && row.pinned) togglePin(oldId);
          refresh();
        } catch {
          // Best effort: the old row simply stays in Ended.
        }
        onPrefs();
      }),
    [guarded, row, assumeEnded, confirm, qc, land, refresh, onPrefs, navigate],
  );

  const end = useCallback(
    () =>
      endTerm.end({
        termId: row.term.id,
        name: row.titleSource === "fallback" ? undefined : row.title,
        harness: termHarness(row.term),
        cwd: row.term.cwd,
        stale: row.term.stale,
        // Known over (a dead pane or an `ended` fact); a stale row with neither keeps A4's "not answering" copy.
        ended: row.term.pane_dead || row.term.ended !== undefined,
        paused: endedKind(row.term) === "paused",
        loss: unsavedLoss(row.live?.status?.save),
      }),
    [endTerm, row],
  );

  const copyAttach = useCallback(async (): Promise<void> => {
    const text = rowActions(row).attachText;
    if (text === null) {
      toast.err("Not copied: this terminal id is not a plain token.");
      return;
    }
    try {
      await navigator.clipboard.writeText(text);
      toast.ok("Copied. Run it on the host machine.");
    } catch (e) {
      toast.err(`Could not copy: ${e instanceof Error ? e.message : String(e)}`);
    }
  }, [row]);

  const rename = useCallback(
    (given: string) => {
      const label = cleanLabel(given) || null;
      if (row.term.label === undefined) {
        setLabel(row.term.id, label);
        onPrefs();
      } else if (label !== row.label || (label !== null && row.live !== null && row.live.name_source !== "operator")) {
        // The same label again is for a session that does not have it yet.
        writeTermPrefs(qc, row.term.id, { label, name_session: true }).then(
          (named) => {
            if (!named) toast.err("The terminal is renamed. Its session could not keep the name.");
          },
          (e: unknown) => toast.err(`The label was not saved, so the old one is back: ${refusal(e)}`),
        );
      }
    },
    [qc, row, onPrefs],
  );
  const pin = useCallback(() => {
    if (row.term.pinned === undefined) {
      togglePin(row.term.id);
      onPrefs();
      return;
    }
    const pinned = !row.pinned;
    writeTermPrefs(qc, row.term.id, { pinned }).catch((e: unknown) =>
      toast.err(`The terminal was not ${pinned ? "pinned" : "unpinned"}: ${refusal(e)}`),
    );
  }, [qc, row, onPrefs]);

  return {
    busy: launching || endTerm.pending,
    canEnd: endTerm.available,
    restart,
    duplicate,
    end,
    copyAttach,
    rename,
    pin,
  };
}
