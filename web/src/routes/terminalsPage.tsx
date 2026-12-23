// HUBDOOR — /terminals, the Terminals hub's list page. Pure client join of the
// `["terms"]` rows and the live-status rows (HUBCORE: joinHub / filterHub /
// orderHub); no server of its own. Rows open /terminals/:id. Live-status is a
// LEFT join: while it loads or fails the list still renders from the term rows.
// HUBHOST: launching is a first-class action of this page. "New session" opens
// the LaunchDialog; `?launch=1&resume=<sid>` OPENS it prefilled (a GET never
// launches, the operator confirms) and the two params are stripped at once.
// The dialog is mounted above every state of the page (loading, error, empty).
// HUBACT: every row carries HubRowActions (pin, End/Remove, restart, duplicate,
// rename, copy attach command); labels and pins are browser-local (termPrefs)
// and re-read on change and on a `storage` event. Ended rows (pane dead or
// holder gone) stay in the collapsed Ended group until removed, with one
// confirmed "Clear ended".

import { TermLimitNote } from "../terminal/hub/TermLimitNote";
import { UploadEntry } from "../terminal/sendfile/UploadEntry";
import { useCallback, useEffect, useMemo, useRef, useState, type ReactElement } from "react";
import { Link, useLocation, useNavigate } from "react-router-dom";
import { useIsFetching, useQueryClient } from "@tanstack/react-query";
import { StateCard } from "@kb/ui/StateCard";
import { Icon } from "@kb/ui/icons";
import { StateMark } from "@kb/ui/StateMark";
import { Menu, type MenuItem } from "@kb/ui/Menu";
import { useIdentity } from "../hooks/useArtifactHost";
import { useLiveSessions } from "../hooks/useLiveSessions";
import { useDocumentTitle } from "../hooks/useDocumentTitle";
import { useNowTick } from "../hooks/useNowTick";
import { useIsMobile } from "../hooks/useIsMobile";
import { relativeAge } from "../lib/time";
import { toast } from "../lib/toast";
import { killTerm } from "../api/terms";
import { isLaunchHarness } from "../lib/termLaunch";
import { useTerms } from "../terminal/useTerms";
import { LaunchDialog } from "../terminal/hub/LaunchDialog";
import { useConfirm } from "../components/ConfirmProvider";
import { pruneLeftSuppressed } from "../terminal/phone/lineFact";
import { LABELS_KEY, PINS_KEY, loadPrefs, prunePrefs } from "../terminal/hub/termPrefs";
import { HubRowActions } from "../terminal/hub/HubRowActions";
import { EndAllLive } from "../terminal/hub/EndAllLive";
import { isEndedRow } from "../terminal/hub/hubActions";
import { AttentionMarks } from "../terminal/hub/AttentionMarks";
import { splitChips } from "../terminal/hub/splitChips";
import { PressureStrip } from "../terminal/pause/PressureStrip";
import { KeepMark, PausingNote, ResumeButton } from "../terminal/pause/RowPause";
import { pauseCopy } from "../terminal/pause/pauseCopy";
import { canResume, endedKind, endedLine, endedWord, groupHub, pausedGroupOpen, resumeAllOffered, resumeAllTargets } from "../terminal/pause/pauseModel";
import { markKilledSeen } from "../terminal/pause/killedSeen";
import { usePauseActions, useTermMemory } from "../terminal/pause/usePause";
import { HubFab, HubMenuSheet } from "../terminal/hub/HubPhone";
import {
  buildHubUrl,
  FROM_HUB_STATE,
  filterHub,
  hubFilterOptions,
  joinHub,
  orderHub,
  parseHubUrl,
  termHarness,
  type HubRow,
  type HubTier,
} from "../terminal/hub/termHub";
import "../styles/terminalsHub.css";
import "../styles/terminalsHubPhone.css";

const TIER_LABEL: Record<HubTier, string> = {
  needs: "needs you",
  pinned: "pinned",
  working: "working",
  idle: "idle",
  ended: "ended",
};

/** States the row spells out in words; the rest rely on the mark's shape. */
const STATE_WORD: ReadonlySet<HubTier> = new Set<HubTier>(["needs", "ended"]);

function HubItem({
  row,
  now,
  onPrefs,
  phone,
  onBusy,
  offHint = false,
}: {
  row: HubRow;
  now: number;
  onPrefs: () => void;
  phone: boolean;
  onBusy: (id: string, busy: boolean) => void;
  /** BPH-S3: the daemon says automatic pausing is off, so a killed row says how to turn it on. */
  offHint?: boolean;
}): ReactElement {
  const { term, live, tier } = row;
  // BPH-S3: a paused or killed row says what happened in words and offers Resume; any other row is unchanged.
  const kind = endedKind(term);
  const pauseLine = kind === "paused" || kind === "killed" ? endedLine(term) : null;
  const since = tier === "needs" ? row.needsSince : term.started_unix;
  const age = relativeAge(since, now);
  const last = live?.last_line ? ` · ${live.last_line}` : "";
  // DK-HUB: the desktop row is the phone row's two-line anatomy (a StateMark, the title, a second line
  // with a word only for needs/ended) at desktop scale; only the item's wrapper class and the busy
  // callback differ. The row link's accessible name carries the state (the mark itself is decorative).
  return (
    <li
      className={`kb-hub__item${phone ? " kb-hub__item--phone" : ""}`}
      data-testid="hub-item"
      data-term={term.id}
      {...(phone ? { "data-tier": tier } : {})}
    >
      <Link
        className="kb-hub__row"
        to={buildHubUrl({ id: term.id })}
        state={FROM_HUB_STATE}
        data-testid="hub-row"
        data-tier={tier}
        data-term={term.id}
        aria-label={`${kind === "paused" || kind === "killed" ? endedWord(kind) : TIER_LABEL[tier]}, ${row.title}, ${termHarness(term)}, ${row.project}, ${age}`}
      >
        <span className="kb-hub__lead" aria-hidden="true">
          <StateMark state={tier} />
        </span>
        <span className="kb-hub__main">
          <span className="kb-hub__nameline">
            <span className="kb-hub__name">{row.title}</span>
            {row.pinned ? <Icon.Pin className="kb-hub__pinmark" width={12} height={12} aria-hidden="true" /> : null}
          </span>
          <span className="kb-hub__line2">
            {pauseLine !== null ? (
              <span className="kb-hub__state kb-pause__state" data-tier={tier} data-kind={kind} data-testid="hub-pause-line">
                {pauseLine}
              </span>
            ) : STATE_WORD.has(tier) ? (
              <span className="kb-hub__state" data-tier={tier}>
                {TIER_LABEL[tier]}
              </span>
            ) : null}
            {term.unresponsive === true ? (
              <span className="kb-hub__state" data-testid="hub-unresponsive">
                {pauseCopy.notAnswering}
              </span>
            ) : null}
            <PausingNote term={term} />
            <KeepMark term={term} />
            <AttentionMarks termId={term.id} />
            <span className="kb-hub__meta">
              {row.project} · {termHarness(term)}
              {term.renderer === "fullscreen" ? " · full screen" : null}
              {last}
            </span>
          </span>
          {kind === "killed" && offHint ? (
            <span className="kb-pause__hint" data-testid="hub-pause-hint">
              {pauseCopy.turnOnHint}
            </span>
          ) : null}
        </span>
        <span className="kb-hub__age">{age}</span>
      </Link>
      {/* HUBPHONE seam: the named slot the phone layout places; HUBACT fills it. */}
      <div className="kb-hub__actions" data-slot="hub-row-actions">
        {canResume(term) ? <ResumeButton term={term} /> : null}
        <HubRowActions row={row} onPrefs={onPrefs} {...(phone ? { onBusyChange: (b: boolean) => onBusy(term.id, b) } : {})} />
      </div>
    </li>
  );
}

function HubList(): ReactElement {
  const { terms, isLoading, isError } = useTerms();
  const confirm = useConfirm();
  const live = useLiveSessions();
  const qc = useQueryClient();
  const navigate = useNavigate();
  const loc = useLocation();
  const now = useNowTick();
  // PHUIHUB: the phone hub is a different layout over the same data and handlers. The gate is the
  // one the row actions use (and the CSS breakpoint), so row, header and styling agree.
  const phone = useIsMobile();
  const [menuOpen, setMenuOpen] = useState(false);
  // Terminals whose rename input or row sheet is open: the New session button steps aside.
  const [busyIds, setBusyIds] = useState<ReadonlySet<string>>(() => new Set());
  const markBusy = useCallback((id: string, busy: boolean) => {
    setBusyIds((prev) => {
      if (prev.has(id) === busy) return prev;
      const next = new Set(prev);
      if (busy) next.add(id);
      else next.delete(id);
      return next;
    });
  }, []);
  // Labels and pins live in this browser (termPrefs); `prefsRev` re-reads them
  // after an action here or a change from another tab.
  const [prefsRev, setPrefsRev] = useState(0);
  const bumpPrefs = useCallback(() => setPrefsRev((n) => n + 1), []);
  // eslint-disable-next-line react-hooks/exhaustive-deps
  const prefs = useMemo(() => loadPrefs(), [prefsRev]);
  useEffect(() => {
    const onStorage = (e: StorageEvent) => {
      if (e.key === null || e.key === LABELS_KEY || e.key === PINS_KEY) bumpPrefs();
    };
    window.addEventListener("storage", onStorage);
    return () => window.removeEventListener("storage", onStorage);
  }, [bumpPrefs]);
  const fetching = useIsFetching({ queryKey: ["terms"] });
  // BPH-S3: the pressure facts (strip, "Resume all" only while calm, the killed row's "turn on" hint).
  const { mem } = useTermMemory({ poll: true });
  const pauseActions = usePauseActions();
  // "Resume all" re-checks calm before EACH resume (a rise in pressure stops the sweep): a ref the sweep reads.
  const memCalm = useRef(false);
  memCalm.current = mem?.state === "calm";
  const [clearing, setClearing] = useState(false);
  const { filter } = useMemo(() => parseHubUrl(loc.pathname, loc.search), [loc.pathname, loc.search]);

  // Deep link, consumed ONCE: latch `launch`/`resume` from the URL we mounted
  // at, then strip them (replace, filters kept) so reload and Back never
  // reopen the dialog. Only the dialog's Launch click ever POSTs.
  const [deep] = useState(() => {
    const u = parseHubUrl(loc.pathname, loc.search);
    return u.launch ? { resume: u.resume } : null;
  });
  const [launchOpen, setLaunchOpen] = useState(deep !== null);
  const [prefill, setPrefill] = useState<{ resumeSid: string } | undefined>(
    deep?.resume ? { resumeSid: deep.resume } : undefined,
  );
  const newBtn = useRef<HTMLButtonElement | null>(null);
  // Keyed on the navigation entry: the mount-time latch covers first paint, and
  // an in-page navigation to `?launch=1&resume=` (a later Continue door) is
  // consumed the same way, once per entry.
  const consumedKey = useRef<string | null>(null);
  useEffect(() => {
    if (consumedKey.current === loc.key) return;
    const u = parseHubUrl(loc.pathname, loc.search);
    if (!u.launch) return;
    consumedKey.current = loc.key;
    setPrefill(u.resume ? { resumeSid: u.resume } : undefined);
    setLaunchOpen(true);
    navigate(buildHubUrl({ filter }), { replace: true });
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [loc.key]);
  const refresh = useCallback(() => void qc.invalidateQueries({ queryKey: ["terms"] }), [qc]);
  const openLaunch = useCallback(() => {
    setPrefill(undefined);
    setLaunchOpen(true);
  }, []);
  const closeLaunch = useCallback(() => {
    setLaunchOpen(false);
    setPrefill(undefined);
    queueMicrotask(() => newBtn.current?.focus());
  }, []);
  const onLaunched = useCallback(
    (id: string, harness: string) => {
      void qc.invalidateQueries({ queryKey: ["terms"] });
      navigate(buildHubUrl({ id }), { state: { ...FROM_HUB_STATE, launched: { id, harness } } });
    },
    [qc, navigate],
  );

  useDocumentTitle("Terminals");

  const all = useMemo(() => joinHub(terms, live.rows, prefs), [terms, live.rows, prefs]);
  const { rows } = useMemo(() => orderHub(filterHub(all, filter)), [all, filter]);
  // Drop labels/pins of terminals that are gone, but only from a SUCCESSFUL,
  // settled, non-empty list: one failed or in-flight read must never wipe them.
  const idKey = useMemo(() => terms.map((t) => t.id).join(","), [terms]);
  // Once per id-set change: a fetching 0/1/0 flip over the same ids must not re-prune.
  const lastPruned = useRef<string | null>(null);
  useEffect(() => {
    if (isLoading || isError || fetching > 0 || idKey === "") return;
    if (lastPruned.current === idKey) return;
    lastPruned.current = idKey;
    prunePrefs(idKey.split(","));
    pruneLeftSuppressed(idKey.split(","));
  }, [idKey, isLoading, isError, fetching]);
  const needsCount = useMemo(() => all.filter((r) => r.tier === "needs").length, [all]);
  const options = useMemo(() => hubFilterOptions(all), [all]);

  let state: ReactElement | null = null;
  if (isLoading) state = <StateCard kind="loading" title="Loading terminals" />;
  else if (isError && terms.length === 0) {
    state = (
      <div data-testid="hub-list-error">
        <StateCard
          kind="degraded"
          title="Cannot read the terminal list"
          reason="The daemon did not answer the terminal list."
          actions={[
            { label: "Retry", key: "retry", onClick: () => void qc.invalidateQueries({ queryKey: ["terms"] }) },
          ]}
        />
      </div>
    );
  } else if (terms.length === 0) {
    state = (
      <div data-testid="hub-empty">
        <StateCard kind="empty" title="No terminals yet" reason="Running terminals will be listed here." />
        {phone ? (
          <button type="button" className="kb-hub__emptynew" data-testid="hub-empty-new" onClick={openLaunch}>
            <Icon.Plus aria-hidden="true" />
            <span>New session</span>
          </button>
        ) : null}
      </div>
    );
  }

  const filtered = filter.project !== null || filter.harness !== null || filter.needs;
  const groups = groupHub(rows, isEndedRow);
  const liveRows = groups.live;
  const endedRows = groups.ended;
  const pausedRows = groups.paused;
  const killedRows = groups.killed;
  const killedIdKey = killedRows.map((r) => r.term.id).join(",");
  // The hub showing the killed group IS the operator seeing it: the tab bar's mark clears.
  useEffect(() => {
    if (state === null && killedIdKey !== "") markKilledSeen(killedIdKey.split(","));
  }, [state, killedIdKey]);
  const resumeTargets = resumeAllTargets(pausedRows);
  const offerResumeAll = resumeAllOffered(mem, resumeTargets);
  const offHint = mem !== null && mem.mode === "off";
  const clearEnded = async (): Promise<void> => {
    if (clearing || endedRows.length === 0) return;
    const targets = endedRows.map((r) => r.term.id);
    const n = targets.length;
    setClearing(true);
    try {
      const ok = await confirm({
        title: `Remove ${n} ended terminal${n === 1 ? "" : "s"}`,
        body: "This clears the ended entries and their exit statuses from the list. Running terminals are not touched.",
        confirmLabel: "Remove",
      });
      if (!ok) return;
      const failed: string[] = [];
      for (const id of targets) {
        try {
          await killTerm(id);
        } catch {
          failed.push(id);
        }
      }
      refresh();
      if (failed.length === 0) toast.ok(`Removed ${n} of ${n}`);
      else toast.err(`Removed ${n - failed.length} of ${n}; could not remove ${failed.join(", ")}`);
    } finally {
      setClearing(false);
    }
  };
  const chip = (label: string, to: string, on: boolean, extra = "", icon: ReactElement | null = null): ReactElement => (
    <Link
      key={label + to}
      to={to}
      className={`kb-hub__chip${extra}${on ? " is-on" : ""}`}
      aria-current={on ? "true" : undefined}
      data-testid="hub-chip"
    >
      {icon}
      {label}
    </Link>
  );
  const itemProps = { now, onPrefs: bumpPrefs, phone, onBusy: markBusy };
  const fabHidden = launchOpen || menuOpen || busyIds.size > 0;
  const shortList = rows.length <= 3;

  const needsPill = (
    <button
      key="needs"
      type="button"
      className={`kb-hub__chip kb-hub__chip--needs kb-hub__chip--pill${filter.needs ? " is-on" : ""}`}
      data-testid="hub-needs-filter"
      aria-pressed={filter.needs}
      aria-label={`Needs you, ${needsCount}`}
      title="Needs you"
      onClick={() => navigate(buildHubUrl({ filter: { ...filter, needs: !filter.needs } }))}
    >
      <Icon.Warn aria-hidden="true" width={14} height={14} />
      {phone ? null : <span aria-hidden="true">Needs you</span>}
      <span aria-hidden="true">{needsCount}</span>
    </button>
  );
  // DK-HUB: at most MAX_INLINE_CHIPS project chips inline (the active one always among them); the rest
  // sit behind one "+N" menu whose items navigate through the same URL builder as the chips.
  const projectChips = phone ? { shown: options.projects, more: [] as string[] } : splitChips(options.projects, filter.project);
  const projectTo = (p: string): string =>
    buildHubUrl({ filter: { ...filter, project: filter.project === p ? null : p } });
  const moreItems: MenuItem[] = projectChips.more.map((p) => ({
    id: `project-${p}`,
    label: p,
    icon: <Icon.Folder aria-hidden="true" width={14} height={14} />,
    onSelect: () => navigate(projectTo(p)),
  }));
  const moreMenu =
    moreItems.length === 0 ? null : (
      <Menu
        key="more-projects"
        items={moreItems}
        surfaceLabel="More projects"
        trigger={(ctx) => (
          <button
            ref={ctx.ref}
            id={ctx.triggerId}
            type="button"
            className="kb-hub__chip kb-hub__chip--more"
            data-testid="hub-chip-more"
            aria-label={`${moreItems.length} more projects`}
            title="More projects"
            {...ctx.aria}
            onClick={ctx.toggle}
          >
            +{moreItems.length}
          </button>
        )}
      />
    );

  return (
    <section className={`kb-hub${phone ? " kb-hub--phone" : ""}`} data-testid="hub-page" aria-label="Terminals">
      <header className={`kb-hub__head${phone ? " kb-hub__head--phone" : ""}`}>
        <h1 className="kb-hub__title">Terminals</h1>
        {phone ? (
          <>
            <UploadEntry variant="icon" />
            <button
              type="button"
              className="kb-hub__iconbtn"
              data-testid="hub-menu"
              aria-label="More"
              title="More"
              aria-haspopup="dialog"
              aria-expanded={menuOpen}
              onClick={() => setMenuOpen(true)}
            >
              <Icon.More aria-hidden="true" />
            </button>
          </>
        ) : (
          <>
            <TermLimitNote variant="hub" />
            <UploadEntry variant="compact" />
            <button
              ref={newBtn}
              type="button"
              className="kb-hub__new"
              data-testid="hub-new"
              onClick={openLaunch}
            >
              New session
            </button>
          </>
        )}
      </header>
      {state}
      {state === null && (
      <>
      <PressureStrip rows={all} phone={phone} />
      <nav className="kb-hub__filters" aria-label="Filter terminals">
        {needsPill}
        {phone && (options.projects.length > 0 || options.harnesses.filter(isLaunchHarness).length > 0) ? (
          <span className="kb-hub__sep" aria-hidden="true" />
        ) : null}
        {projectChips.shown.map((p) =>
          chip(p, projectTo(p), filter.project === p, "", <Icon.Folder aria-hidden="true" width={14} height={14} />),
        )}
        {moreMenu}
        {phone && options.projects.length > 0 && options.harnesses.filter(isLaunchHarness).length > 0 ? (
          <span className="kb-hub__sep" aria-hidden="true" />
        ) : null}
        {options.harnesses.filter(isLaunchHarness).map((h) =>
          chip(h, buildHubUrl({ filter: { ...filter, harness: filter.harness === h ? null : h } }), filter.harness === h),
        )}
      </nav>
      {rows.length === 0 ? (
        <div data-testid="hub-no-match">
          <StateCard
            kind="empty"
            title="No terminals match"
            reason={filtered ? "No terminal matches these filters." : undefined}
            actions={[{ label: "Clear filters", key: "clear", onClick: () => navigate(buildHubUrl({})) }]}
          />
        </div>
      ) : (
        <>
          <ul className="kb-hub__list" data-testid="hub-live">
            {liveRows.map((r) => (
              <HubItem key={r.term.id} row={r} {...itemProps} />
            ))}
          </ul>
          {phone ? null : <EndAllLive rows={rows} admitted filtered={filtered} onDone={refresh} />}
          {pausedRows.length > 0 && (
            <details
              className="kb-pause__group kb-hub__ended"
              data-testid="hub-paused"
              data-kind="paused"
              open={pausedGroupOpen(pausedRows, now)}
            >
              <summary>
                {phone ? <Icon.Chevron className="kb-hub__chev" aria-hidden="true" width={14} height={14} /> : null}
                <span>{pauseCopy.groupPaused(pausedRows.length)}</span>
                {offerResumeAll ? (
                  <button
                    type="button"
                    className="kb-pause__keep kb-pause__all"
                    data-testid="hub-resume-all"
                    disabled={pauseActions.all.running}
                    onClick={(e) => {
                      // A button inside <summary> must not toggle the group.
                      e.preventDefault();
                      e.stopPropagation();
                      void pauseActions.resumeAll(resumeTargets, () => memCalm.current);
                    }}
                  >
                    {pauseActions.all.running
                      ? pauseCopy.resumeAllBusy(pauseActions.all.done, pauseActions.all.total)
                      : pauseCopy.resumeAll(resumeTargets.length)}
                  </button>
                ) : null}
              </summary>
              <ul className="kb-hub__list">
                {pausedRows.map((r) => (
                  <HubItem key={r.term.id} row={r} {...itemProps} />
                ))}
              </ul>
            </details>
          )}
          {killedRows.length > 0 && (
            <details className="kb-pause__group kb-hub__ended" data-testid="hub-killed" data-kind="killed" open>
              <summary>
                {phone ? <Icon.Chevron className="kb-hub__chev" aria-hidden="true" width={14} height={14} /> : null}
                <Icon.Warn aria-hidden="true" width={14} height={14} />
                <span>{pauseCopy.groupKilled(killedRows.length)}</span>
              </summary>
              <ul className="kb-hub__list">
                {killedRows.map((r) => (
                  <HubItem key={r.term.id} row={r} {...itemProps} offHint={offHint} />
                ))}
              </ul>
            </details>
          )}
          {endedRows.length > 0 && (
            <div className="kb-hub__ended-wrap">
              <details className="kb-hub__ended" data-testid="hub-ended">
                <summary>
                  {phone ? <Icon.Chevron className="kb-hub__chev" aria-hidden="true" width={14} height={14} /> : null}
                  {pauseCopy.groupEnded(endedRows.length)}
                </summary>
                <ul className="kb-hub__list">
                  {endedRows.map((r) => (
                    <HubItem key={r.term.id} row={r} {...itemProps} />
                  ))}
                </ul>
              </details>
              <button
                type="button"
                className="kb-hub__clear"
                data-testid="hub-clear-ended"
                disabled={clearing}
                aria-label="Clear ended"
                title="Clear ended"
                onClick={() => void clearEnded()}
              >
                <Icon.Trash aria-hidden="true" />
              </button>
            </div>
          )}
          {phone ? null : (
            <p className="kb-hub__note" data-testid="hub-prefs-note">
              Labels and pins stay in this browser.
            </p>
          )}
        </>
      )}
      </>
      )}
      {phone ? (
        <HubFab innerRef={newBtn} extended={state !== null || shortList} hidden={fabHidden} onClick={openLaunch} />
      ) : null}
      {phone && menuOpen ? (
        <HubMenuSheet rows={rows} filtered={filtered} onDone={refresh} onClose={() => setMenuOpen(false)} />
      ) : null}
      <LaunchDialog
        open={launchOpen}
        admitted
        prefill={prefill}
        onClose={closeLaunch}
        onLaunched={onLaunched}
      />
    </section>
  );
}

export default function TerminalsPageRoute(): ReactElement {
  const identity = useIdentity();
  if (identity === null) return <StateCard kind="loading" title="Loading terminals" />;
  if (identity.terminal_admitted !== true) {
    return (
      <StateCard
        kind="refused"
        title="Terminals are not enabled"
        reason="This daemon does not admit terminal access for this caller."
      />
    );
  }
  return <HubList />;
}
