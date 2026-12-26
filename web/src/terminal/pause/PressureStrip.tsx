// BPH-S3 — the read-only pressure strip at the top of the hub, and its "Next to pause" queue.
// Data is `GET /api/terms/memory` through the finite-stale `["term","memory"]` query (no stream of its
// own; the SSE bridge invalidates it on term.memory and term.pause). Nothing here decides anything: the
// daemon names the candidates and their status; this file draws them, with the two verbs that matter
// (Keep running, Pause now). Phone: one line plus a chevron that opens a sheet with the queue.

import { useId, useState, type ReactElement } from "react";
import { Icon } from "@kb/ui/icons";
import type { TermPauseCandidate } from "../../api/generated/TermPauseCandidate";
import { unsavedNote } from "../../lib/unsaved";
import type { HubRow } from "../hub/termHub";
import { HubSheet } from "../hub/HubSheet";
import { formatBytes, formatIdle, pauseCopy } from "./pauseCopy";
import { isKeptCandidate, queueRows, statusWord, stripModel } from "./pauseModel";
import { usePauseActions, useTermMemory } from "./usePause";
import "./pause.css";

function Queue({ rows, cands, phone }: { rows: readonly HubRow[]; cands: readonly TermPauseCandidate[]; phone: boolean }): ReactElement {
  const actions = usePauseActions();
  const byId = new Map(rows.map((r) => [r.term.id, r] as const));
  const shown = queueRows(cands);
  return (
    <div className={`kb-pause__queue${phone ? " kb-pause__queue--phone" : ""}`} data-testid="pause-queue">
      <h2 className="kb-pause__queuetitle">{pauseCopy.nextToPause}</h2>
      {shown.length === 0 ? (
        <p className="kb-pause__muted">{pauseCopy.nextToPauseEmpty}</p>
      ) : (
        <ul className="kb-pause__queuelist">
          {shown.map((c) => {
            const row = byId.get(c.id);
            const kept = isKeptCandidate(c);
            return (
              <li className="kb-pause__cand" key={c.id} data-testid="pause-cand" data-term={c.id} data-status={c.eligible ? "eligible" : (c.veto ?? "unknown")}>
                <span className="kb-pause__candname">{row?.title ?? c.id}</span>
                <span className="kb-pause__candfacts">
                  {[formatIdle(c.idle_secs) === "" ? "" : pauseCopy.queueIdle(formatIdle(c.idle_secs)), formatBytes(c.anon_bytes)]
                    .filter((p) => p !== "")
                    .join(" · ")}
                </span>
                <span className="kb-pause__chip" data-testid="pause-cand-status">
                  {statusWord(c)}
                </span>
                {row !== undefined ? (
                  <span className="kb-pause__candacts">
                    <button
                      type="button"
                      className="kb-pause__btn"
                      data-testid="pause-cand-keep"
                      disabled={actions.busy.has(c.id)}
                      onClick={() => void actions.keep(c.id, !kept)}
                    >
                      {kept ? pauseCopy.stopKeeping : pauseCopy.keepRunning}
                    </button>
                    <button
                      type="button"
                      className="kb-pause__btn"
                      data-testid="pause-cand-pause"
                      disabled={actions.busy.has(c.id)}
                      onClick={() => void actions.pause(row.term, row.live ?? undefined)}
                    >
                      {pauseCopy.pauseNow}
                    </button>
                  </span>
                ) : null}
              </li>
            );
          })}
        </ul>
      )}
    </div>
  );
}

/** The terminal the machine would stop next, with the one thing that prevents it. */
function AtRisk({ row, bytes }: { row: HubRow; bytes: number }): ReactElement {
  const actions = usePauseActions();
  const unsaved = unsavedNote(row.live?.status?.save);
  return (
    <p className="kb-pause__brake" data-testid="pause-strip-risk">
      {unsaved === null
        ? pauseCopy.atRisk(row.title, formatBytes(bytes))
        : pauseCopy.atRiskUnsaved(row.title, formatBytes(bytes), unsaved.label)}{" "}
      <button
        type="button"
        className="kb-pause__btn"
        data-testid="pause-strip-risk-pause"
        disabled={actions.busy.has(row.term.id)}
        onClick={() => void actions.pause(row.term, row.live ?? undefined)}
      >
        {pauseCopy.pauseNow}
      </button>
    </p>
  );
}

/** Draws nothing until the daemon answers (and nothing at all on a daemon without the feature). */
export function PressureStrip({ rows, phone }: { rows: readonly HubRow[]; phone: boolean }): ReactElement | null {
  const { mem } = useTermMemory({ poll: true });
  const [open, setOpen] = useState(false);
  const regionId = useId();
  if (mem === null) return null;
  const m = stripModel(mem);
  const rowOf = (id: string): HubRow | undefined => rows.find((r) => r.term.id === id);
  const risk = mem.at_risk;
  const riskRow = risk === undefined ? undefined : rowOf(risk.id);
  const hasQueue = mem.candidates.length > 0 || mem.mode !== "off";
  return (
    <section className="kb-pause__strip" data-testid="pause-strip" data-tone={m.tone} data-mode={mem.mode} aria-label="Memory">
      <p className="kb-pause__striptext" data-testid="pause-strip-text">
        {m.text}
      </p>
      {m.brake !== null ? (
        <p className="kb-pause__brake" data-testid="pause-strip-brake">
          {m.brake}
        </p>
      ) : null}
      {risk !== undefined && riskRow !== undefined ? <AtRisk row={riskRow} bytes={risk.bytes} /> : null}
      {(mem.near_limit ?? []).map((t) => (
        <p className="kb-pause__muted" key={t.id} data-testid="pause-strip-near" data-term={t.id}>
          {pauseCopy.nearLimit(rowOf(t.id)?.title ?? t.id, formatBytes(t.bytes), formatBytes(t.limit_bytes))}
        </p>
      ))}
      {m.tone === "tight" && mem.nothing_idle ? (
        <p className="kb-pause__muted" data-testid="pause-strip-nothing">
          {pauseCopy.notifyNothingIdle}
        </p>
      ) : null}
      {hasQueue ? (
        <button
          type="button"
          className="kb-pause__stripbtn"
          data-testid="pause-strip-toggle"
          aria-expanded={open}
          aria-controls={open && !phone ? regionId : undefined}
          aria-label={open ? pauseCopy.stripCollapse : pauseCopy.stripExpand}
          title={open ? pauseCopy.stripCollapse : pauseCopy.stripExpand}
          onClick={() => setOpen((v) => !v)}
        >
          <Icon.Chevron aria-hidden="true" width={14} height={14} className={open ? "kb-pause__chev is-open" : "kb-pause__chev"} />
        </button>
      ) : null}
      {open && !phone ? (
        <div id={regionId} className="kb-pause__region">
          <Queue rows={rows} cands={mem.candidates} phone={false} />
        </div>
      ) : null}
      {open && phone ? (
        <HubSheet title={pauseCopy.stripSheetTitle} id="kb-pause-sheet" onClose={() => setOpen(false)}>
          <Queue rows={rows} cands={mem.candidates} phone />
        </HubSheet>
      ) : null}
    </section>
  );
}
