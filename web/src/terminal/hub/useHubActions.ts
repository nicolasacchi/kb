// HUBACT — the side-effecting half of a hub row's actions. Every mutation goes
// through the existing terminal routes via api/terms (`POST /api/terms`,
// `POST /api/terms/{id}/kill`); nothing here marks a row ended or removed by
// itself, the `["terms"]` refetch (SSE bridge or the invalidate below) does.

import { useCallback, useRef, useState } from "react";
import { useNavigate } from "react-router-dom";
import { useQueryClient } from "@tanstack/react-query";
import { TermsApiError, killTerm, launchTerm } from "../../api/terms";
import { useConfirmOptional } from "../../components/ConfirmProvider";
import { NOT_ANSWERING_END, useEndTerm } from "../../components/TermControls";
import { launchBody } from "../../lib/termLaunch";
import { toast } from "../../lib/toast";
import { TERMINAL_CAP_TYPE, problemDetail, rowActions } from "./hubActions";
import { buildHubUrl, termHarness, type HubRow } from "./termHub";
import { setLabel, togglePin } from "./termPrefs";

export interface HubRowController {
  /** True while any action of this row is in flight (buttons disable). */
  busy: boolean;
  /** False outside a confirm host: End/Remove render nothing rather than ask nobody. */
  canEnd: boolean;
  restart: () => Promise<void>;
  duplicate: () => Promise<void>;
  /** End (live row) or Remove (ended/stale row, stale reap-only): confirm first, then ONE kill. */
  end: () => Promise<void>;
  copyAttach: () => Promise<void>;
  /** Save a label (empty clears). */
  rename: (label: string) => void;
  pin: () => void;
}

function launchFailure(verb: string, e: unknown): void {
  if (e instanceof TermsApiError && e.type === TERMINAL_CAP_TYPE) {
    // Honest, never worked around: no retry, no other terminal is touched.
    toast.err(`Terminal limit reached: ${problemDetail(e.message)}`);
    return;
  }
  toast.err(`could not ${verb}: ${e instanceof Error ? e.message : String(e)}`);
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
    (id: string, harness: string) => {
      refresh();
      navigate(buildHubUrl({ id }), { state: { launched: { id, harness } } });
    },
    [navigate, refresh],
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
    () =>
      guarded(async () => {
        if (!rowActions(row).duplicate) return;
        const { harness, cwd } = row.term;
        // `duplicate` already means a launchable harness and cwd; this narrows the nullable wire facts.
        if (harness === null || cwd === null) return;
        try {
          const r = await launchTerm(launchBody(harness, cwd, undefined, row.term.renderer));
          land(r.id, harness);
        } catch (e) {
          launchFailure("duplicate", e);
        }
      }),
    [guarded, row, land],
  );

  const assumeEnded = opts?.assumeEnded === true;
  const restart = useCallback(
    () =>
      guarded(async () => {
        const acts = rowActions(assumeEnded ? { ...row, term: { ...row.term, pane_dead: true } } : row);
        const plan = acts.restart;
        if (!plan.ok) return;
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
        let newId: string;
        try {
          const r = await launchTerm(launchBody(harness, cwd, plan.sid, row.term.renderer));
          newId = r.id;
        } catch (e) {
          launchFailure("restart", e);
          return;
        }
        // The new terminal inherits the label and the pin before we leave the page.
        if (row.label !== null) setLabel(newId, row.label);
        if (row.pinned) togglePin(newId);
        land(newId, harness);
        try {
          await killTerm(oldId, undefined, { reapOnly: row.term.stale === true });
          // Only once the old row is really gone does it give up its prefs.
          if (row.label !== null) setLabel(oldId, null);
          if (row.pinned) togglePin(oldId);
          refresh();
        } catch {
          // Best effort: the old row simply stays in Ended.
        }
        onPrefs();
      }),
    [guarded, row, assumeEnded, confirm, land, refresh, onPrefs],
  );

  const end = useCallback(
    () =>
      endTerm.end({
        termId: row.term.id,
        harness: termHarness(row.term),
        cwd: row.term.cwd,
        stale: row.term.stale,
        ended: row.term.pane_dead,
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
      toast.err(`could not copy: ${e instanceof Error ? e.message : String(e)}`);
    }
  }, [row]);

  const rename = useCallback(
    (label: string) => {
      setLabel(row.term.id, label === "" ? null : label);
      onPrefs();
    },
    [row.term.id, onPrefs],
  );
  const pin = useCallback(() => {
    togglePin(row.term.id);
    onPrefs();
  }, [row.term.id, onPrefs]);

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
