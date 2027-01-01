import { Fragment, useEffect, useMemo, useState, type ReactNode } from "react";
import { useQuery } from "@tanstack/react-query";
import { Link, useLocation } from "react-router-dom";
import Admin from "../components/settings/Admin";
import DaemonConfig from "../components/settings/DaemonConfig";
import Ebooks from "../components/settings/Ebooks";
import Errors from "../components/settings/Errors";
import Excluded from "../components/settings/Excluded";
import Live from "../components/settings/Live";
import Overview from "../components/settings/Overview";
import Pipeline from "../components/settings/Pipeline";
import Preferences from "../components/settings/Preferences";
import Quarantine from "../components/settings/Quarantine";
import Shares from "../components/settings/Shares";
import Slo from "../components/settings/Slo";
import Tabs, { type TabSpec } from "../components/settings/Tabs";
import Traffic from "../components/settings/Traffic";
import Users from "../components/settings/Users";
import VitalSigns from "../components/VitalSigns";
import { useConfirm } from "../components/ConfirmProvider";
import { GuestsSettingsRow } from "../components/guests/GuestsDoors";
import {
  fetchIdentity,
  fetchZeroHitQueries,
  fetchZeroHitQueriesAll,
  type Identity,
} from "../api/client";
import { useDocumentTitle } from "../hooks/useDocumentTitle";
import { useActiveKb } from "../hooks/useActiveKb";
import { useEbooks } from "../hooks/useEbooks";
import { useIdentity } from "../hooks/useArtifactHost";
import TerminalCommandsSection from "../terminal/commands/settings/TerminalCommandsSection";
import ColoursSection from "../terminal/colours/ColoursSection";
import TerminalPrefsSection from "../terminal/phone/TerminalPrefsSection";
import MemorySettings from "../terminal/pause/MemorySettings";
import PushSection from "../terminal/push/PushSection";
import { AloneSetting } from "../terminal/restart/AloneSwitch";
import RulesSection from "../terminal/rules/RulesSection";
import { relTime } from "../lib/commentFmt";
import { censusRead, censusReset, CENSUS_LABELS, type Census } from "../lib/census";

function fmtUptime(startedAt: string): string {
  const t0 = Date.parse(startedAt);
  if (!Number.isFinite(t0)) return "?";
  let s = Math.max(0, Math.floor((Date.now() - t0) / 1000));
  const d = Math.floor(s / 86400);
  s -= d * 86400;
  const h = Math.floor(s / 3600);
  s -= h * 3600;
  const m = Math.floor(s / 60);
  if (d > 0) return `${d}d ${h}h`;
  if (h > 0) return `${h}h ${m}m`;
  if (m > 0) return `${m}m`;
  return `${s}s`;
}

function shortSha(sha: string | undefined): string | null {
  if (!sha || sha === "unknown") return null;
  return sha.replace(/-dirty$/, "").slice(0, 7) + (sha.endsWith("-dirty") ? "-dirty" : "");
}

export const GROUP_DAEMON = "This daemon";
export const GROUP_PIPELINE = "Pipeline";
export const GROUP_YOU = "You";

const CENSUS_ZERO_HIT_LIMIT = 100;

type ZeroHitRow = { kb: string; query: string; count: number; lastSeen: string };

// W1.pulse — the feature census. Standing rule 3's evidence
// surface: local-only usage counters from `lib/census.ts` (never leave
// this machine — the panel says so) plus the zero-hit query list (per-kb
// + fleet-wide), each query a one-click link back into search. Lives as
// its own tab so `/settings#census` (VitalSigns' deep link) resolves via
// Tabs' existing hash-selects-tab-by-id contract.
function CensusSection() {
  const activeKb = useActiveKb();
  const confirm = useConfirm();
  const [counts, setCounts] = useState<Census>(() => censusRead());

  const zeroHitKb = useQuery({
    queryKey: ["zeroHitQueries", activeKb, CENSUS_ZERO_HIT_LIMIT] as const,
    enabled: !!activeKb,
    queryFn: ({ signal }) =>
      fetchZeroHitQueries(activeKb as string, CENSUS_ZERO_HIT_LIMIT, signal),
    staleTime: 0,
  });
  const zeroHitAll = useQuery({
    queryKey: ["zeroHitQueries", "all", CENSUS_ZERO_HIT_LIMIT] as const,
    queryFn: ({ signal }) =>
      fetchZeroHitQueriesAll(CENSUS_ZERO_HIT_LIMIT, 1, signal),
    staleTime: 0,
  });

  const rows = useMemo<ZeroHitRow[]>(() => {
    // Dedupe by (kb, query) — the per-kb call and the fleet-wide fan-out
    // both cover `activeKb`; the fleet-wide row wins (same ring, same
    // shape) since it arrives second.
    const byKey = new Map<string, ZeroHitRow>();
    for (const g of zeroHitKb.data ?? []) {
      if (!activeKb) break;
      byKey.set(`${activeKb}::${g.query}`, {
        kb: activeKb,
        query: g.query,
        count: g.count,
        lastSeen: g.last_seen,
      });
    }
    for (const entry of zeroHitAll.data ?? []) {
      for (const g of entry.groups) {
        byKey.set(`${entry.kb}::${g.query}`, {
          kb: entry.kb,
          query: g.query,
          count: g.count,
          lastSeen: g.last_seen,
        });
      }
    }
    return Array.from(byKey.values()).sort((a, b) =>
      a.lastSeen < b.lastSeen ? 1 : a.lastSeen > b.lastSeen ? -1 : 0,
    );
  }, [zeroHitKb.data, zeroHitAll.data, activeKb]);

  const entries = Object.entries(counts);

  return (
    <>
      <section className="settings__section" id="census" aria-label="feature census">
        <h2 className="settings__h2">Feature census (this browser only)</h2>
        <p className="settings__hint">
          Counts of how often you reach for a handful of in-progress
          features (atlas opens, saved/recalled cameras, resurface review
          sessions, zero-hit retries, lobby explores). They help decide what
          to build next, for example which page earns its own tab.
        </p>
        <p className="settings__hint">
          Stored in this browser's localStorage. It is never sent anywhere,
          and this is the only place it is shown.
        </p>
        {entries.length === 0 ? (
          <p className="kb-census__empty">No feature usage recorded yet.</p>
        ) : (
          <ul className="kb-census__list">
            {entries.map(([key, n]) => (
              <li key={key} className="kb-census__row">
                <span className="kb-census__label">
                  {CENSUS_LABELS[key] ?? key}
                </span>
                <span className="kb-census__val">{n}</span>
              </li>
            ))}
          </ul>
        )}
        <button
          type="button"
          className="settings__btn settings__btn--sm settings__btn--danger"
          disabled={entries.length === 0}
          onClick={async () => {
            const ok = await confirm({
              title: "Reset feature census?",
              body: "Clears every local usage counter in this browser. This can't be undone.",
              confirmLabel: "Reset",
            });
            if (!ok) return;
            censusReset();
            setCounts(censusRead());
          }}
        >
          reset counters
        </button>
      </section>

      <section className="settings__section" aria-label="searches without a hit">
        <h2 className="settings__h2">Searches without a hit</h2>
        <p className="settings__hint">
          Searches that found nothing since this daemon started. The list is
          kept in memory only, so a restart empties it.
        </p>
        {rows.length === 0 ? (
          <p className="kb-census__empty">No search came up empty yet.</p>
        ) : (
          <ul className="kb-census__list">
            {rows.map((r) => (
              <li key={`${r.kb}::${r.query}`} className="kb-census__row">
                <Link
                  to={`/search?kb=${encodeURIComponent(r.kb)}&q=${encodeURIComponent(r.query)}`}
                  className="kb-census__query"
                  title={`retry “${r.query}” in ${r.kb}`}
                >
                  {r.query}
                </Link>
                <span className="kb-census__kb">{r.kb}</span>
                <span className="kb-census__count">{r.count}×</span>
                <span className="kb-census__age">{relTime(r.lastSeen)}</span>
              </li>
            ))}
          </ul>
        )}
      </section>
    </>
  );
}

// Operator dashboard. Header strip surfaces daemon identity (name +
// version + build + uptime); the tab list below holds fourteen panels in
// three labelled groups: "This daemon" (observability + daemon actions),
// "Pipeline" (Pipeline/Traffic) and "You" (browser-local Preferences/Census).
export default function Settings() {
  useDocumentTitle("Settings");
  const { key: navKey } = useLocation();
  const activeKb = useActiveKb();
  const [identity, setIdentity] = useState<Identity | null>(null);
  // CMDSETTINGS — the Terminal commands tab exists only for an admitted caller.
  const terminalAdmitted = useIdentity()?.terminal_admitted === true;
  // The Ebooks tab exists only when there is a Folio to send books to.
  const hasFolio = useEbooks().data?.folio === true;
  const [identityError, setIdentityError] = useState<string | null>(null);
  // Re-render once a minute so the uptime badge stays current without
  // hammering setInterval at sub-second granularity.
  const [, setTick] = useState(0);
  useEffect(() => {
    const id = setInterval(() => setTick((n) => n + 1), 60_000);
    return () => clearInterval(id);
  }, []);

  useEffect(() => {
    let cancelled = false;
    const ctrl = new AbortController();
    fetchIdentity(ctrl.signal)
      .then((id) => {
        if (!cancelled) setIdentity(id);
      })
      .catch((e) => {
        if (!cancelled && e?.name !== "AbortError") {
          setIdentityError(String(e?.message ?? e));
        }
      });
    return () => {
      cancelled = true;
      ctrl.abort();
    };
  }, []);

  const tabs: TabSpec[] = useMemo(
    () => [
      { id: "overview", label: "Overview", group: GROUP_DAEMON, body: () => <Overview /> },
      { id: "live", label: "Live", group: GROUP_DAEMON, body: () => <Live /> },
      // CT-F5 — corpus-health SLOs; `/settings#slo` resolves via Tabs'
      // hash-selects-tab-by-id.
      { id: "slo", label: "SLOs", group: GROUP_DAEMON, body: () => <Slo /> },
      { id: "errors", label: "Errors", group: GROUP_DAEMON, body: () => <Errors /> },
      {
        id: "quarantine",
        label: "Quarantine",
        group: GROUP_DAEMON,
        body: () => <Quarantine />,
      },
      { id: "excluded", label: "Excluded", group: GROUP_DAEMON, body: () => <Excluded /> },
      { id: "shares", label: "Shares", group: GROUP_DAEMON, body: () => <Shares /> },
      ...(hasFolio
        ? [
            {
              id: "ebooks",
              label: "Ebooks",
              group: GROUP_DAEMON,
              headed: true,
              body: () => <Ebooks />,
            },
          ]
        : []),
      { id: "config", label: "Config", group: GROUP_DAEMON, headed: true, body: () => <DaemonConfig /> },
      { id: "users", label: "Users", group: GROUP_DAEMON, headed: true, body: () => <Users /> },
      { id: "admin", label: "Admin", group: GROUP_DAEMON, body: () => <Admin /> },
      { id: "pipeline", label: "Pipeline", group: GROUP_PIPELINE, body: () => <Pipeline /> },
      { id: "traffic", label: "Traffic", group: GROUP_PIPELINE, body: () => <Traffic /> },
      {
        id: "preferences",
        label: "Preferences",
        group: GROUP_YOU,
        headed: true,
        body: () => <Preferences />,
      },
      { id: "census", label: "Census", group: GROUP_YOU, headed: true, body: () => <CensusSection /> },
      ...(terminalAdmitted
        ? [
            {
              id: "terminal-commands",
              label: "Terminal commands",
              group: GROUP_YOU,
              headed: true,
              body: () => <TerminalCommandsSection />,
            },
            // PHINPREF: browser-local terminal prefs (phone direct typing, notifications), then the devices
            // that get push messages, which the daemon keeps.
            {
              id: "terminal",
              label: "Terminal",
              group: GROUP_YOU,
              body: () => (
                <>
                  <TerminalPrefsSection />
                  <AloneSetting />
                  <ColoursSection />
                  <RulesSection />
                  <PushSection />
                </>
              ),
            },
            // BPH-S3: pause to free memory (Off / Show only / On, idle floor, preset, notify).
            { id: "terminal-memory", label: "Terminal memory", group: GROUP_YOU, body: () => <MemorySettings /> },
          ]
        : []),
    ],
    [terminalAdmitted, hasFolio],
  );

  const metaParts: { key: string; node: ReactNode }[] = [];
  if (identity?.host && identity.host !== identity.name)
    metaParts.push({
      key: "host",
      node: (
        <span className="settings__badge settings__badge--host" title="hostname">
          {identity.host}
        </span>
      ),
    });
  if (identity?.version)
    metaParts.push({
      key: "version",
      node: (
        <span className="settings__badge" title="kb version">
          v{identity.version}
        </span>
      ),
    });
  const sha = shortSha(identity?.build_sha);
  if (sha)
    metaParts.push({
      key: "sha",
      node: (
        <span className="settings__badge" title="build commit">
          {sha}
        </span>
      ),
    });
  if (identity?.started_at)
    metaParts.push({
      key: "up",
      node: (
        <span className="settings__badge" title={`started ${identity.started_at}`}>
          up {fmtUptime(identity.started_at)}
        </span>
      ),
    });
  if (identity?.kbs && identity.kbs.length > 0)
    metaParts.push({
      key: "kbs",
      node: (
        <span className="settings__badge" title="kbs on this daemon">
          {identity.kbs.length} kb{identity.kbs.length === 1 ? "" : "s"}
        </span>
      ),
    });

  return (
    <div className="kb-page settings">
      <header className="settings__header" aria-label="daemon identity">
        <h1 className="settings__title">{identity?.name ?? "daemon"}</h1>
        <p className="settings__meta">
          {metaParts.map((m, i) => (
            <Fragment key={m.key}>
              {i > 0 && (
                <span className="settings__meta-sep" aria-hidden="true">
                  {" \u00b7 "}
                </span>
              )}
              {m.node}
            </Fragment>
          ))}
        </p>
        {identityError && (
          <div className="settings__error" role="alert">
            identity unreachable: {identityError}
          </div>
        )}
      </header>

      <VitalSigns kb={activeKb} />
      <GuestsSettingsRow />

      {/* Keyed on admission and on the Folio: both arrive after first paint,
          and a remount re-reads `#terminal-commands` or `#ebooks` once that
          tab exists. */}
      <Tabs
        key={`${terminalAdmitted ? "term" : "base"}${hasFolio ? "+folio" : ""}`}
        tabs={tabs}
        label="settings sections"
        navKey={navKey}
      />
    </div>
  );
}
