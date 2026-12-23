// BPH-S3 — Settings > Terminals > Memory: Off / Show only / On, the idle floor, the pressure preset and the
// notify toggle, with the dry-run summary ("Would have paused N sessions this week.") and the last acts.
//
// Config persists through the existing `PUT /api/config` path (#13: persist-to-loaded-file + in-process
// restart), with only `terminal.pause.*` changed. The terminal tier gates it (a token caller is refused 403
// and the page says "Not saved"). Nothing here edits an unlisted key; the footer says terminals are never
// limited in number.

import { useState, type ReactElement } from "react";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import {
  ConfigValidationError,
  fetchDaemonConfig,
  mergeConfig,
  saveDaemonConfig,
  type DaemonConfig,
} from "../../api/config";
import { useTerms } from "../useTerms";
import { joinHub } from "../hub/termHub";
import { loadPrefs } from "../hub/termPrefs";
import { formatClock, pauseCopy } from "./pauseCopy";
import { actOutcome } from "./pauseModel";
import {
  IDLE_CHOICES,
  PRESETS,
  nextMode,
  presetOf,
  readPauseSettings,
  withPauseSettings,
  type PauseMode,
  type PauseSettings,
  type PresetId,
} from "./settingsModel";
import { TERM_MEMORY_KEY, useTermMemory } from "./usePause";
import "./pause.css";

const CONFIG_KEY = ["term", "pause", "config"] as const;
const PRESET_WORDS: Record<PresetId, string> = {
  early: pauseCopy.settings.presetEarly,
  balanced: pauseCopy.settings.presetBalanced,
  late: pauseCopy.settings.presetLate,
};

export default function MemorySettings(): ReactElement {
  const qc = useQueryClient();
  const cfg = useQuery({ queryKey: CONFIG_KEY, queryFn: ({ signal }) => fetchDaemonConfig(signal), staleTime: 0 });
  const { mem } = useTermMemory();
  const { terms } = useTerms();
  const [saving, setSaving] = useState(false);
  const [note, setNote] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);

  if (cfg.isPending) return <p data-testid="pauseset-loading">{pauseCopy.settings.saving}</p>;
  if (cfg.isError || cfg.data === undefined) {
    return (
      <p role="alert" data-testid="pauseset-error">
        {pauseCopy.settings.loadFailed}
      </p>
    );
  }
  const data = cfg.data;
  const live = readPauseSettings(data.config);
  const preset = presetOf(live);

  const save = async (patch: Partial<PauseSettings>, then?: string): Promise<void> => {
    if (saving) return;
    setSaving(true);
    setError(null);
    setNote(null);
    try {
      const pristine = data.config;
      const draft = withPauseSettings(structuredClone(pristine), patch) as unknown as DaemonConfig;
      await saveDaemonConfig(mergeConfig(pristine, draft));
      setNote(then ?? pauseCopy.settings.saved);
      await qc.invalidateQueries({ queryKey: CONFIG_KEY });
      void qc.invalidateQueries({ queryKey: TERM_MEMORY_KEY });
    } catch (e) {
      setError(e instanceof ConfigValidationError || e instanceof Error ? e.message : pauseCopy.settings.saveFailed);
    } finally {
      setSaving(false);
    }
  };

  const onMode = (choice: PauseMode): void => {
    const { mode, startedInShowOnly } = nextMode(live.mode, choice);
    if (mode === live.mode) return;
    void save({ mode }, startedInShowOnly ? pauseCopy.settings.firstEnable : undefined);
  };

  const names = new Map(joinHub(terms, [], loadPrefs()).map((h) => [h.term.id, h.title] as const));
  const acts = (mem?.last_acts ?? []).slice(0, 10);
  const modes: readonly { id: PauseMode; label: string }[] = [
    { id: "off", label: pauseCopy.settings.modeOff },
    { id: "dry_run", label: pauseCopy.settings.modeShowOnly },
    { id: "on", label: pauseCopy.settings.modeOn },
  ];

  return (
    <section className="kb-pauseset" aria-label={pauseCopy.settings.title} data-testid="pauseset">
      <p className="muted">{pauseCopy.settings.help}</p>
      <fieldset className="kb-pauseset__row kb-pauseset__modes" data-testid="pauseset-mode">
        <legend>{pauseCopy.settings.mode}</legend>
        {modes.map((m) => (
          <label key={m.id}>
            <input
              type="radio"
              name="pause-mode"
              value={m.id}
              checked={live.mode === m.id}
              disabled={saving}
              onChange={() => onMode(m.id)}
            />{" "}
            {m.label}
          </label>
        ))}
      </fieldset>
      <label className="kb-pauseset__row">
        <span>{pauseCopy.settings.idle}</span>
        <select
          data-testid="pauseset-idle"
          value={IDLE_CHOICES.includes(live.idle_secs) ? live.idle_secs : "custom"}
          disabled={saving}
          onChange={(e) => {
            const n = Number(e.target.value);
            if (Number.isFinite(n) && n > 0) void save({ idle_secs: n });
          }}
        >
          {IDLE_CHOICES.includes(live.idle_secs) ? null : (
            <option value="custom" disabled>
              {Math.round(live.idle_secs / 60)} min
            </option>
          )}
          {pauseCopy.settings.idleChoices.map((c) => (
            <option key={c.secs} value={c.secs}>
              {c.label}
            </option>
          ))}
        </select>
      </label>
      <label className="kb-pauseset__row">
        <span>{pauseCopy.settings.preset}</span>
        <select
          data-testid="pauseset-preset"
          value={preset ?? "custom"}
          disabled={saving}
          onChange={(e) => {
            const p = PRESETS.find((x) => x.id === e.target.value);
            if (p !== undefined) void save({ arm_psi: p.psi, arm_swap_pct: p.swap });
          }}
        >
          {preset === null ? (
            <option value="custom" disabled>
              {pauseCopy.settings.presetDetails(live.arm_psi, live.arm_swap_pct)}
            </option>
          ) : null}
          {PRESETS.map((p) => (
            <option key={p.id} value={p.id}>
              {PRESET_WORDS[p.id]}
            </option>
          ))}
        </select>
        <span className="muted" data-testid="pauseset-preset-details">
          {pauseCopy.settings.presetDetails(live.arm_psi, live.arm_swap_pct)}
        </span>
      </label>
      <label>
        <input
          type="checkbox"
          data-testid="pauseset-notify"
          checked={live.notify}
          disabled={saving}
          onChange={(e) => void save({ notify: e.target.checked })}
        />{" "}
        {pauseCopy.settings.notify}
      </label>
      {live.mode === "dry_run" && mem !== null ? (
        <p data-testid="pauseset-would">{pauseCopy.settings.wouldPause(mem.would_pause_7d)}</p>
      ) : null}
      {acts.length > 0 ? (
        <div>
          <h3>{pauseCopy.settings.lastActs}</h3>
          <ul className="kb-pauseset__acts" data-testid="pauseset-acts">
            {acts.map((a, i) => (
              <li key={`${a.term}-${a.at_unix}-${i}`}>
                {[formatClock(a.at_unix), names.get(a.term) ?? a.term, pauseCopy.settings.outcome[actOutcome(a.kind)]].filter((p) => p !== "").join(" · ")}
              </li>
            ))}
          </ul>
        </div>
      ) : null}
      <p className="muted" data-testid="pauseset-harness">
        {pauseCopy.settings.harness}
      </p>
      <p className="muted">{pauseCopy.settings.footer}</p>
      {note !== null ? (
        <p role="status" data-testid="pauseset-note">
          {note}
        </p>
      ) : null}
      {error !== null ? (
        <p role="alert" data-testid="pauseset-save-error">
          {error}
        </p>
      ) : null}
    </section>
  );
}
