// HUBDOOR — /terminals, the Terminals hub's list page. Its rows are the ONE
// client join every terminal surface reads (useSwitchRows: the `["terms"]`
// rows left-joined with the live-status rows, in HUBCORE order, names
// remembered as they are seen), so a row here is the same object, with the
// same name, as in the switcher, the rail and the preview card. The page adds
// only its own filters (filterHub) and grouping; no server of its own. Rows
// open /terminals/:id. While live-status loads or fails the list still renders
// from the term rows.
// TERMUI: the page leads with a tally of every terminal by run state, and the
// list is ALWAYS grouped: the named groups first (terminal/groups/), then by
// project (hubGroups). A group's running terminals come first, its completed
// ones folded underneath. A row says what its terminal is
// doing (HubItem), previews it on hover and warms the terminal panel.
// HUBHOST: launching is a first-class action of this page. "New session" opens
// the LaunchDialog; `?launch=1&resume=<sid>` OPENS it prefilled (a GET never
// launches, the operator confirms); `?launch=1&past=1` opens it at the past
// sessions, `?launch=1&from=<terminal id>` with that terminal's project first. The params are stripped at once.
// The dialog is mounted above every state of the page (loading, error, empty).
// HUBACT: every row carries HubRowActions (pin, End/Remove, restart, duplicate,
// rename, copy attach command); labels and pins are the runner's, or this
// browser's own for a runner that cannot keep them (the shared join decides). Ended rows (pane dead or holder gone) stay
// in their project's Completed group until removed, with one confirmed
// "Clear completed" for the whole view. A stale row is removed reap-only (BPH-A4):
// a terminal that is merely not answering may be alive, and one that answers is
// named and left running, never ended in bulk.
// SEARCH: a field searches one text in all terminals and in the past conversations
// (HubSearch); on a phone it opens from an icon in the header, so the list keeps its
// place. It is there without a terminal too: the past has more than what runs.

import { TermLimitNote } from "../terminal/hub/TermLimitNote";
import { UploadEntry } from "../terminal/sendfile/UploadEntry";
import { useCallback, useEffect, useMemo, useRef, useState, type ReactElement } from "react";
import { Link, useLocation, useNavigate } from "react-router-dom";
import { useIsFetching, useQueryClient } from "@tanstack/react-query";
import { StateCard } from "@kb/ui/StateCard";
import { Icon } from "@kb/ui/icons";
import { Menu, type MenuItem } from "@kb/ui/Menu";
import { useIdentity } from "../hooks/useArtifactHost";
import { useDocumentTitle } from "../hooks/useDocumentTitle";
import { useNowTick } from "../hooks/useNowTick";
import { useIsMobile } from "../hooks/useIsMobile";
import { toast } from "../lib/toast";
import { isNotStale, killTerm } from "../api/terms";
import { isLaunchHarness } from "../lib/termLaunch";
import { useTerms } from "../terminal/useTerms";
import { LaunchDialog } from "../terminal/hub/LaunchDialog";
import { SavedLaunchMenu } from "../terminal/launches/SavedLaunchMenu";
import { TimerNews } from "../terminal/launches/TimerNews";
import { CloneNews } from "../terminal/fromrepo/CloneCard";
import { launchUnderWay, useLaunchUnderWay } from "../terminal/launches/startTerminal";
import { useTermLaunches } from "../terminal/launches/useLaunches";
import { useTermStarts } from "../terminal/starts/useTermStarts";
import { useConfirm } from "../components/ConfirmProvider";
import { pruneLeftSuppressed } from "../terminal/phone/lineFact";
import { prunePrefs } from "../terminal/hub/termPrefs";
import { useSwitchRows } from "../terminal/hub/useSwitchRows";
import { EndAllLive } from "../terminal/hub/EndAllLive";
import { clearCompletedPlan, isEndedRow, type ClearCompletedPlan } from "../terminal/hub/hubActions";
import { HubItem } from "../terminal/hub/HubItem";
import { groupHub } from "../terminal/hub/hubGroups";
import { useFreshPlaces } from "../terminal/groups/heldPlaces";
import { useGroups } from "../terminal/groups/useGroups";
import { HubGroupSection } from "../terminal/hub/HubGroupSection";
import { HubSearch, SEARCH_LABEL, searchClosed, searchedOn, searchEntry } from "../terminal/hub/HubSearch";
import { countRuns } from "../terminal/hub/runState";
import { RunTally } from "../terminal/charts";
import { prefetchTerminalPanel } from "../terminal/prefetchPanel";
import { splitChips } from "../terminal/hub/splitChips";
import { PressureStrip } from "../terminal/pause/PressureStrip";
import { TurnsProvider, TurnsStrip } from "../terminal/turns/Turns";
import { PlanLimitsStrip } from "../terminal/limits/PlanLimits";
import { pauseCopy } from "../terminal/pause/pauseCopy";
import { groupHub as groupByPause, pausedGroupOpen, resumeAllOffered, resumeAllTargets } from "../terminal/pause/pauseModel";
import { markKilledSeen } from "../terminal/pause/killedSeen";
import { usePauseActions, useTermMemory } from "../terminal/pause/usePause";
import { RestartedGroup } from "../terminal/pause/RestartedGroup";
import { HubFab, HubMenuSheet } from "../terminal/hub/HubPhone";
import { CompareDoor } from "../terminal/compare/CompareDoor";
import { boardOf } from "../terminal/hub/boards";
import { ElsewhereGroup } from "../terminal/hub/ElsewhereGroup";
import { blockedElsewhereCount, busyPlaces } from "../terminal/hub/elsewhere";
import { HubAsks, HubMore } from "../terminal/hub/HubMore";
import { useLiveSessions } from "../hooks/useLiveSessions";
import { useSlates } from "../hooks/useSlates";
import { forgetQuestion } from "../terminal/compare/lastQuestion";
import { PullsProvider } from "../terminal/pulls/Pulls";
import { ReviewDoor } from "../terminal/review/ReviewDoor";
import { IdeasDoor } from "../terminal/ideas/IdeasDoor";
import { ManyBar, ManyDoor } from "../terminal/many/ManyBar";
import { canChoose } from "../terminal/many/manyModel";
import { useMany } from "../terminal/many/manyStore";
import {
  buildHubUrl,
  FROM_HUB_STATE,
  filterHub,
  hubFilterOptions,
  parseHubUrl,
} from "../terminal/hub/termHub";
import "../styles/terminalsHub.css";
import "../styles/terminalsHubPhone.css";

function HubList(): ReactElement {
  // The page is opened: every row is under the heading it belongs to now, and stays there while it is looked at.
  useFreshPlaces(null);
  useGroups();
  const { terms, isLoading, isError } = useTerms();
  const confirm = useConfirm();
  const qc = useQueryClient();
  const navigate = useNavigate();
  const loc = useLocation();
  const now = useNowTick();
  // PHUIHUB: the phone hub is a different layout over the same data and handlers. The gate is the
  // one the row actions use (and the CSS breakpoint), so row, header and styling agree.
  const phone = useIsMobile();
  const [menuOpen, setMenuOpen] = useState(false);
  // On a phone: closed, opened by its icon, or open again on the way back to what it found (without the keyboard).
  const [searchOpen, setSearchOpen] = useState<false | "icon" | "back">(() => (searchedOn(searchEntry(loc)) ? "back" : false));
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
  // The operator is about to open a terminal from here: fetch its panel chunk once the page is idle.
  useEffect(() => {
    if (typeof window.requestIdleCallback === "function") {
      const idle = window.requestIdleCallback(() => prefetchTerminalPanel());
      return () => window.cancelIdleCallback(idle);
    }
    const timer = window.setTimeout(prefetchTerminalPanel, 200);
    return () => window.clearTimeout(timer);
  }, []);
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
  // reopen the dialog. Only a press in the dialog ever POSTs.
  const [deep] = useState(() => {
    const u = parseHubUrl(loc.pathname, loc.search);
    return u.launch ? { resume: u.resume, anyway: u.anyway, past: u.past, from: u.from } : null;
  });
  const [launchOpen, setLaunchOpen] = useState(deep !== null);
  const [prefill, setPrefill] = useState<{ resumeSid: string; anyway?: boolean } | undefined>(
    deep?.resume ? { resumeSid: deep.resume, anyway: deep.anyway } : undefined,
  );
  const [launchPast, setLaunchPast] = useState(deep?.past === true);
  const [launchFrom, setLaunchFrom] = useState<string | null>(deep?.from ?? null);
  // New session in a named group, from its heading.
  const [launchGroup, setLaunchGroup] = useState<string | undefined>(undefined);
  const newBtn = useRef<HTMLButtonElement | null>(null);
  // The choice of several terminals for one message. Its way in keeps the focus when the choice is left.
  const choosing = useMany((s) => s.on);
  const manyDoor = useRef<HTMLButtonElement | null>(null);
  // Keyed on the navigation entry: the mount-time latch covers first paint, and
  // an in-page navigation to `?launch=1&resume=` (a later Continue door) is
  // consumed the same way, once per entry.
  const consumedKey = useRef<string | null>(null);
  useEffect(() => {
    if (consumedKey.current === loc.key) return;
    const u = parseHubUrl(loc.pathname, loc.search);
    if (!u.launch) return;
    consumedKey.current = loc.key;
    setPrefill(u.resume ? { resumeSid: u.resume, anyway: u.anyway } : undefined);
    setLaunchPast(u.past);
    setLaunchFrom(u.from);
    setLaunchGroup(undefined);
    setLaunchOpen(true);
    navigate(buildHubUrl({ filter }), { replace: true });
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [loc.key]);
  const refresh = useCallback(() => void qc.invalidateQueries({ queryKey: ["terms"] }), [qc]);
  // Read with the page, so the launcher opens with its lists and nothing moves down in it.
  useTermLaunches();
  useTermStarts();
  const launching = useLaunchUnderWay();
  const launchIn = useCallback((group?: string) => {
    if (launchUnderWay()) return;
    setPrefill(undefined);
    setLaunchPast(false);
    setLaunchFrom(null);
    setLaunchGroup(group);
    setLaunchOpen(true);
  }, []);
  const openLaunch = useCallback(() => launchIn(), [launchIn]);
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

  // Every terminal, joined and ordered once for the whole app (labels, pins and remembered names
  // are live in it, and it is what remembers a name for the day its terminal ends). Filtering an
  // ordered list keeps its order, so the page sorts nothing itself.
  const all = useSwitchRows();
  const rows = useMemo(() => filterHub(all, filter), [all, filter]);
  // BPH-S3: paused and out-of-memory rows have groups of their own, and so do the terminals a restart
  // of the machine took; the project groups hold the rest.
  const pauseGroups = useMemo(() => groupByPause(rows, isEndedRow), [rows]);
  const projectRows = useMemo(() => {
    const own = new Set([...pauseGroups.paused, ...pauseGroups.killed, ...pauseGroups.restarted]);
    return own.size === 0 ? rows : rows.filter((r) => !own.has(r));
  }, [rows, pauseGroups]);
  const groups = useMemo(() => groupHub(projectRows), [projectRows]);
  // Every terminal, whatever the filter: how many are working, how many stopped.
  const tally = useMemo(() => countRuns(all.map((r) => r.run)), [all]);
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
    forgetQuestion(idKey.split(","));
  }, [idKey, isLoading, isError, fetching]);
  // ELSEWHERE: the sessions no terminal is bound to. A question of one of them counts with the terminals' own, and
  // nowhere else: they are in no tally, and nothing here can end one or write to it.
  const { rows: live } = useLiveSessions();
  const asksElsewhere = useMemo(() => blockedElsewhereCount(live, terms), [live, terms]);
  const busyElsewhere = useMemo(() => busyPlaces(live, terms), [live, terms]);
  const needsCount = useMemo(() => all.filter((r) => r.tier === "needs").length + asksElsewhere, [all, asksElsewhere]);
  const { slates } = useSlates();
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

  // Once the list is read, also when it is empty.
  const searchable = !isLoading && (!isError || terms.length > 0);
  const filtered = filter.project !== null || filter.harness !== null || filter.needs;
  const pausedRows = pauseGroups.paused;
  const killedRows = pauseGroups.killed;
  const restartedRows = pauseGroups.restarted;
  const killedIdKey = killedRows.map((r) => r.term.id).join(",");
  // The hub showing the killed group IS the operator seeing it: the tab bar's mark clears.
  useEffect(() => {
    if (state === null && killedIdKey !== "") markKilledSeen(killedIdKey.split(","));
  }, [state, killedIdKey]);
  const resumeTargets = resumeAllTargets(pausedRows);
  const offerResumeAll = resumeAllOffered(mem, resumeTargets);
  const offHint = mem !== null && mem.mode === "off";
  const itemProps = { now, phone, onBusy: markBusy };
  // Dead panes plus stale rows. A stale row is removed reap-only (BPH-A4), so one that answers after
  // all is named and left running (see `clearCompletedPlan`). Paused, out-of-memory and restarted rows
  // are not in it (BPH-S3): they resume, so each is removed on its own, or its group by its own button.
  const clearPlan = clearCompletedPlan(projectRows);
  const clearable = clearPlan.targets;
  const clearEnded = async (plan: ClearCompletedPlan): Promise<void> => {
    const { targets } = plan;
    if (clearing || targets.length === 0) return;
    const n = targets.length;
    setClearing(true);
    try {
      const ok = await confirm({ title: plan.title, body: plan.body, confirmLabel: "Remove" });
      if (!ok) return;
      const failed: string[] = [];
      const alive: string[] = [];
      for (const { id, stale } of targets) {
        try {
          // A stale row is removed reap-only (BPH-A4): a holder that answers after all is left running.
          await killTerm(id, undefined, { reapOnly: stale });
        } catch (e) {
          if (isNotStale(e)) alive.push(id);
          else failed.push(id);
        }
      }
      refresh();
      const removed = n - failed.length - alive.length;
      if (failed.length === 0 && alive.length === 0) toast.ok(`Removed ${n} of ${n}`);
      else {
        const parts = [`Removed ${removed} of ${n}`];
        if (alive.length > 0) {
          const verb = alive.length === 1 ? "is" : "are";
          parts.push(`${alive.join(", ")} answered and ${verb} still running (left alone)`);
        }
        if (failed.length > 0) parts.push(`could not remove ${failed.join(", ")}`);
        toast.err(parts.join("; "));
      }
    } finally {
      setClearing(false);
    }
  };
  // The key is the chip's identity (its kind and value), never its URL: the URL changes with every
  // filter, and a chip that remounted on activation would drop the keyboard focus it holds.
  const chip = (kind: "project" | "harness", label: string, to: string, on: boolean): ReactElement => (
    <Link
      key={`${kind}:${label}`}
      to={to}
      className={`kb-hub__chip${on ? " is-on" : ""}`}
      aria-current={on ? "true" : undefined}
      data-testid="hub-chip"
    >
      {kind === "project" ? (
        <>
          <Icon.Folder aria-hidden="true" width={14} height={14} />
          {/* A directory name in a right-to-left script reads in its own direction. */}
          <span dir="auto">{label}</span>
        </>
      ) : (
        label
      )}
    </Link>
  );
  const fabHidden = launchOpen || menuOpen || busyIds.size > 0 || (choosing && state === null);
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
        <ReviewDoor rows={all} />
        {phone ? null : <IdeasDoor />}
        {phone ? null : <CompareDoor />}
        {phone ? (
          <>
            {searchable ? (
              <button
                type="button"
                className="kb-hub__iconbtn"
                data-testid="hub-search-toggle"
                aria-label={SEARCH_LABEL}
                title={SEARCH_LABEL}
                aria-expanded={searchOpen !== false}
                onClick={() => {
                  if (searchOpen !== false) searchClosed();
                  setSearchOpen(searchOpen === false ? "icon" : false);
                }}
              >
                <Icon.Search aria-hidden="true" />
              </button>
            ) : null}
            <UploadEntry variant="icon" />
            <button
              ref={manyDoor}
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
            {state === null && (choosing || all.some(canChoose)) ? <ManyDoor innerRef={manyDoor} /> : null}
            <UploadEntry variant="compact" />
            <button
              ref={newBtn}
              type="button"
              className="kb-hub__new"
              data-testid="hub-new"
              // Not `disabled`: it keeps the focus it may hold.
              aria-disabled={launching || undefined}
              onClick={openLaunch}
            >
              New session
            </button>
            <SavedLaunchMenu onLaunched={onLaunched} />
            <HubMore />
          </>
        )}
      </header>
      <HubAsks />
      <TimerNews now={now} />
      <CloneNews />
      {searchable && (!phone || searchOpen !== false) ? <HubSearch rows={all} busy={busyElsewhere} autoFocus={phone && searchOpen === "icon"} /> : null}
      {state}
      {/* Without a terminal there is no filter to clear, so none applies. */}
      {searchable && terms.length === 0 ? <ElsewhereGroup now={now} phone={phone} /> : null}
      {state === null && (
      <>
      <div className="kb-hub__tally" data-testid="hub-tally">
        <RunTally counts={tally} label="Terminals by state" />
      </div>
      <PressureStrip rows={all} phone={phone} />
      <TurnsStrip now={now} rows={all} />
      <PlanLimitsStrip now={now} rows={all} />
      <nav className="kb-hub__filters" aria-label="Filter terminals">
        {needsPill}
        {phone && (options.projects.length > 0 || options.harnesses.filter(isLaunchHarness).length > 0) ? (
          <span className="kb-hub__sep" aria-hidden="true" />
        ) : null}
        {projectChips.shown.map((p) =>
          chip("project", p, projectTo(p), filter.project === p),
        )}
        {moreMenu}
        {phone && options.projects.length > 0 && options.harnesses.filter(isLaunchHarness).length > 0 ? (
          <span className="kb-hub__sep" aria-hidden="true" />
        ) : null}
        {options.harnesses.filter(isLaunchHarness).map((h) =>
          chip(
            "harness",
            h,
            buildHubUrl({ filter: { ...filter, harness: filter.harness === h ? null : h } }),
            filter.harness === h,
          ),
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
          {restartedRows.length > 0 ? (
            <RestartedGroup
              rows={restartedRows}
              busy={clearing}
              onRemoveAll={() =>
                void clearEnded({
                  ...clearCompletedPlan(restartedRows),
                  title: pauseCopy.dropRestartedTitle(restartedRows.length),
                  body: pauseCopy.dropRestartedBody,
                })
              }
            >
              {restartedRows.map((r) => (
                <HubItem key={r.term.id} row={r} {...itemProps} />
              ))}
            </RestartedGroup>
          ) : null}
          <div className="kb-hub__groups" data-testid="hub-groups">
            {groups.map((g) => (
              <HubGroupSection
                key={g.key}
                group={g}
                board={g.named === null ? boardOf(g, slates) : null}
                now={now}
                phone={phone}
                onBusy={markBusy}
                onNew={launchIn}
              />
            ))}
          </div>
        </>
      )}
      {/* Its own place in the tree: a filter that hides every terminal does not undo what was opened here. */}
      <ElsewhereGroup terms={terms} filter={filter} now={now} phone={phone} />
      {rows.length === 0 ? null : (
        <>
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
          {phone && clearable.length === 0 ? null : (
            <div className="kb-hub__tools" data-testid="hub-tools">
              {phone ? null : <EndAllLive rows={rows} admitted filtered={filtered} onDone={refresh} />}
              {clearable.length > 0 && (
                <button
                  type="button"
                  className="kb-hub__clear"
                  data-testid="hub-clear-ended"
                  disabled={clearing}
                  onClick={() => void clearEnded(clearPlan)}
                >
                  <Icon.Trash aria-hidden="true" />
                  <span>Clear ended</span>
                </button>
              )}
            </div>
          )}
          {phone ? null : (
            <p className="kb-hub__note" data-testid="hub-prefs-note">
              {terms.some((t) => t.label !== undefined)
                ? "Labels and pins are the same on every device."
                : "Labels and pins stay in this browser."}
            </p>
          )}
        </>
      )}
      </>
      )}
      {state === null && choosing ? (
        <ManyBar rows={all} shown={rows} phone={phone} onLeave={() => manyDoor.current?.focus()} />
      ) : null}
      {phone ? (
        <HubFab innerRef={newBtn} extended={state !== null || shortList} hidden={fabHidden} onClick={openLaunch} />
      ) : null}
      {phone && menuOpen ? (
        <HubMenuSheet rows={rows} filtered={filtered} onDone={refresh} onClose={() => setMenuOpen(false)} />
      ) : null}
      <LaunchDialog
        busy={busyElsewhere}
        open={launchOpen}
        admitted
        prefill={prefill}
        past={launchPast}
        group={launchGroup}
        first={launchFrom !== null ? { term: launchFrom } : filter.project !== null ? { project: filter.project } : undefined}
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
      <div className="kb-page kb-page--pad">
        <StateCard
          kind="refused"
          headingLevel={1}
          title="Terminals are not enabled"
          reason="Either terminals are off in this daemon's config ([terminal] enabled), or the daemon does not accept them from this browser."
        />
      </div>
    );
  }
  return (
    <PullsProvider>
      <TurnsProvider>
        <HubList />
      </TurnsProvider>
    </PullsProvider>
  );
}
