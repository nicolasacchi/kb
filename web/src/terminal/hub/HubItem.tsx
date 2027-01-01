// TERMUI — one terminal on the Terminals page: the open link (name, run state
// with its time in state, what the terminal is doing, a line of facts) and the
// row actions beside it. Every string is a React text node; the state is the
// daemon's (see termHub / activity), never read off the screen. On a phone the
// row is the compact two-line card: name, then state and headline.
// The link has NO aria-label: it is named by its content, so what is read is
// what is shown (name, harness, state and time in state, asks / finished, the
// headline, every fact), in that order. Anything that only repeats a word
// beside it (the state mark, the context meter) is hidden from that name. The
// project is the heading and the label of the group the row sits in; under a
// named group's heading it is one of the facts, and a row that is in a named
// group but stands elsewhere (paused, or alone in one an agent made) says that.

import { memo, useState, type ReactElement } from "react";
import { Link } from "react-router-dom";
import { Icon } from "@kb/ui/icons";
import { WaysLine } from "../../components/sessions/WaysLine";
import { rowCount } from "../../lib/sessionWays";
import { relativeAge } from "../../lib/time";
import { unsavedNote } from "../../lib/unsaved";
import { TermAnswer } from "../answer/TermAnswer";
import { Meter, toneForContext } from "../charts";
import { prepareTerminal } from "../enginePool";
import { focusOnOpen } from "../focusIntent";
import { stopNote } from "../goOn/goOn";
import { useLookedAt } from "../looked";
import { ManyCheck, ManyNote } from "../many/ManyRow";
import { keepsOrder } from "../order/ownOrder";
import { ORDER_KEYS } from "../order/useRowOrder";
import { usePeekTrigger } from "../peek";
import { pauseCopy } from "../pause/pauseCopy";
import { canResume, endedKind, endedLine } from "../pause/pauseModel";
import { KeepMark, PausingNote, ResumeButton } from "../pause/RowPause";
import { PullList } from "../pulls/Pulls";
import { Told } from "../told/Told";
import { TurnMark } from "../turns/Turns";
import { AttentionMarks } from "./AttentionMarks";
import { HubRowActions } from "./HubRowActions";
import { RunBadge } from "./RunBadge";
import { finishedSince } from "./activity";
import { focusOpenedTerminal } from "./focusOpened";
import { opensHere } from "./railModel";
import { GroupNote } from "../groups/GroupNote";
import { buildHubUrl, folderOf, FROM_HUB_STATE, type HubRow } from "./termHub";

/** The prefs store announces its own changes (useTermPrefs): the row has nothing to tell the page. */
const prefsAnnounced = (): void => undefined;

/** A repository's slug is its folder in lower case with "-" for other characters: the same name to a reader. */
const plain = (name: string): string => name.toLowerCase().replace(/[^\p{L}\p{N}]/gu, "");

interface HubItemProps {
  row: HubRow;
  /** Epoch milliseconds, the page's clock tick. */
  now: number;
  phone: boolean;
  /** Phone: the row's rename input or sheet opened or closed. Must keep its identity between renders. */
  onBusy: (id: string, busy: boolean) => void;
  /** BPH-S3: the daemon says automatic pausing is off, so a killed row says how to turn it on. */
  offHint?: boolean;
  /** It stands under the heading of a named group. */
  inGroup?: boolean;
}

/**
 * Every join builds every row anew, so a row's own identity says nothing. Its `term` and `live` keep theirs
 * while the daemon's answer for them is unchanged, the rest are plain values, and `activity` is computed
 * from those fields alone (describeActivity).
 */
function sameProps(a: HubItemProps, b: HubItemProps): boolean {
  if (a.now !== b.now || a.phone !== b.phone || a.onBusy !== b.onBusy || a.offHint !== b.offHint || a.inGroup !== b.inGroup) return false;
  let k: keyof HubRow;
  for (k in a.row) if (k !== "activity" && a.row[k] !== b.row[k]) return false;
  return true;
}

export const HubItem = memo(function HubItem({ row, now, phone, onBusy, offHint = false, inGroup = false }: HubItemProps): ReactElement {
  const { term, activity } = row;
  // BPH-S3: a paused, killed or restarted row says what happened in words and offers Resume; any other row is unchanged.
  const kind = endedKind(term);
  const pauseLine = endedLine(term, now);
  const { run } = row;
  const { headline } = activity;
  // While the row shows its answers it says more than the preview, which would lie over them.
  const [answering, setAnswering] = useState(false);
  const peek = usePeekTrigger(term.id, { side: "below", disabled: phone || answering });
  const count = rowCount(term);
  const age = term.started_unix > 0 ? relativeAge(term.started_unix, now) : "";
  const started = age === "" ? null : age === "now" ? "started just now" : `started ${age} ago`;
  const ctxLabel = activity.contextPct === null ? null : `Context ${Math.round(activity.contextPct)}%`;
  const live = run !== "ended";
  // A copy stands in the group of its main folder: its own name is said here. Where nobody can say what it is, or
  // the terminal is in a folder inside the project, that folder is.
  const copy = term.place?.copy;
  const copyLabel = copy === undefined ? null : `copy: ${copy}`;
  const folder = folderOf(row);
  const isElsewhere = copyLabel === null && plain(folder) !== plain(row.project) && term.place?.main !== term.cwd;
  // What the heading over it does not say.
  const where = inGroup ? { fact: "project", name: row.project } : row.groupName !== null ? { fact: "group", name: row.groupName } : null;
  const unsaved = live ? unsavedNote(row.live?.status?.save, now) : null;
  const stopped = live ? stopNote(term.go_on, now) : null;
  const finished = finishedSince(run, row.live, useLookedAt(term.session_id));
  const ended = relativeAge(finished, now);
  const news = finished === null ? null : `finished ${ended === "now" ? "just now" : `${ended} ago`}, not looked at since`;
  return (
    <li
      className={`kb-hub__item${phone ? " kb-hub__item--phone" : ""}${answering ? " kb-hub__item--asks" : ""}`}
      data-testid="hub-item"
      data-term={term.id}
      data-run={run}
      {...(phone ? { "data-tier": row.tier } : {})}
    >
      <ManyCheck row={row} />
      <Link
        className="kb-hub__row"
        to={buildHubUrl({ id: term.id })}
        state={FROM_HUB_STATE}
        data-testid="hub-row"
        data-tier={row.tier}
        data-run={run}
        data-term={term.id}
        aria-keyshortcuts={live && keepsOrder(row) ? ORDER_KEYS : undefined}
        {...peek}
        onPointerDown={(e) => {
          // A finger's press too, though it may be the start of a scroll over the list: that leaves one ticket
          // unused, or lets a connected terminal send for three seconds, and a tap opens its terminal a round trip sooner.
          if (opensHere(e)) prepareTerminal(term.id, e.pointerType === "touch");
        }}
        onKeyDown={(e) => {
          if (e.key === "Enter") prepareTerminal(term.id);
        }}
        onClick={(e) => {
          // This row goes away with its page: focus follows the terminal into the page that opens, to its
          // entry in the column, and from there into the terminal itself after a mouse or pen click.
          if (opensHere(e)) focusOpenedTerminal(term.id);
          focusOnOpen(e, term.id);
        }}
      >
        <span className="kb-hub__nameline">
          {/* dir="auto": a name that starts right-to-left is cut at its END, never at its beginning. */}
          <span className="kb-hub__name" dir="auto">
            {row.title}
          </span>
          {row.pinned ? <Icon.Pin className="kb-hub__pinmark" width={12} height={12} aria-hidden="true" /> : null}
          {/* A terminal that does not answer may have no harness to show: an unknown fact is left out. */}
          {term.harness !== "" ? (
            <span className="kb-hub__harness" data-testid="hub-harness">
              {term.harness}
            </span>
          ) : null}
          {count === null ? null : (
            <span className="kb-ways__count" data-testid="ways-count">
              {count}
            </span>
          )}
        </span>
        <span className="kb-hub__line2">
          {pauseLine !== null ? (
            <span className="kb-hub__state kb-pause__state" data-tier={row.tier} data-kind={kind} data-testid="hub-pause-line">
              {pauseLine}
            </span>
          ) : (
            <RunBadge run={run} since={activity.since} now={now} />
          )}
          {term.unresponsive === true ? (
            <span className="kb-hub__state" data-testid="hub-unresponsive">
              {pauseCopy.notAnswering}
            </span>
          ) : null}
          <PausingNote term={term} />
          <KeepMark term={term} />
          <AttentionMarks termId={term.id} />
          {unsaved === null ? null : (
            <span className="kb-hub__state kb-hub__state--warn" data-testid="hub-unsaved" title={unsaved.text}>
              {unsaved.label}
            </span>
          )}
          {stopped === null ? null : (
            <span className="kb-hub__state kb-hub__state--warn" data-testid="hub-stopped" title={stopped.text}>
              {stopped.label}
            </span>
          )}
          {term.when_done !== undefined ? (
            <span className="kb-hub__state" data-testid="hub-when-done">
              {term.when_done === 1 ? "1 message to send" : `${term.when_done} messages to send`}
            </span>
          ) : null}
          {live ? <TurnMark termId={term.id} /> : null}
          {/* How it ended is said already, and one that ended cannot answer. */}
          {pauseLine !== null && !live ? null : (
            <span className="kb-hub__headline" data-testid="hub-headline" dir="auto">
              {headline}
            </span>
          )}
          {phone && copyLabel !== null ? (
            <span className="kb-hub__where" data-testid="hub-copy" data-fact="copy" dir="auto">
              {copyLabel}
            </span>
          ) : null}
          {phone && where !== null ? (
            <span className="kb-hub__where" data-testid="hub-where" data-fact={where.fact} dir="auto">
              {where.name}
            </span>
          ) : null}
        </span>
        {live ? <Told live={row.live} sid={term.session_id} now={now} whole={phone} /> : null}
        {phone ? (
          news === null ? null : (
            <span className="kb-hub__facts" data-testid="hub-since">
              {news}
            </span>
          )
        ) : (
          <span className="kb-hub__facts" data-testid="hub-facts">
            {news === null ? null : (
              <span className="kb-hub__fact" data-fact="since" data-testid="hub-since">
                {news}
              </span>
            )}
            {where === null ? null : (
              <span className="kb-hub__fact" data-fact={where.fact} data-testid="hub-where">
                <span className="kb-hub__fact-clip" dir="auto">
                  {where.name}
                </span>
              </span>
            )}
            {copyLabel === null ? null : (
              <span className="kb-hub__fact" data-fact="copy" data-testid="hub-copy">
                <span className="kb-hub__fact-clip" dir="auto">
                  {copyLabel}
                </span>
              </span>
            )}
            {isElsewhere ? (
              <span className="kb-hub__fact" data-fact="folder">
                <span className="kb-hub__fact-clip" dir="auto">
                  {folder}
                </span>
              </span>
            ) : null}
            {live && activity.model !== null ? (
              <span className="kb-hub__fact" data-fact="model">
                <span className="kb-hub__fact-clip">{activity.model}</span>
              </span>
            ) : null}
            {live && activity.branch !== null ? (
              <span className="kb-hub__fact" data-fact="branch">
                <span className="kb-hub__fact-clip" dir="auto">
                  {activity.branch}
                </span>
              </span>
            ) : null}
            {live && activity.costUsd !== null ? (
              <span className="kb-hub__fact" data-fact="cost">
                ${activity.costUsd.toFixed(2)}
              </span>
            ) : null}
            {live && ctxLabel !== null ? (
              <span className="kb-hub__fact kb-hub__fact--ctx" data-fact="context">
                {ctxLabel}
                {/* The words beside it already say the reading: the bar is not read a second time. */}
                <Meter
                  value={activity.contextPct}
                  decorative
                  tone={toneForContext(activity.contextPct)}
                  className="kb-hub__ctxmeter"
                />
              </span>
            ) : null}
            {started !== null ? (
              <span className="kb-hub__fact" data-fact="started">
                {started}
              </span>
            ) : null}
            {live && term.go_on?.on === true ? (
              <span className="kb-hub__fact" data-fact="go-on">
                goes on by itself
              </span>
            ) : null}
            {live && term.renderer === "fullscreen" ? (
              <span className="kb-hub__fact" data-fact="renderer">
                own screen
              </span>
            ) : null}
          </span>
        )}
        {kind === "killed" && offHint ? (
          <span className="kb-pause__hint" data-testid="hub-pause-hint">
            {pauseCopy.turnOnHint}
          </span>
        ) : null}
      </Link>
      {canResume(term) ? <ResumeButton term={term} /> : null}
      <HubRowActions
        className="kb-hub__actions"
        row={row}
        onPrefs={prefsAnnounced}
        {...(phone ? { onBusyChange: (b: boolean) => onBusy(term.id, b) } : {})}
      />
      {term.origin === undefined ? null : <WaysLine origin={term.origin} />}
      {live ? <GroupNote row={row} now={now} /> : null}
      {live ? <PullList row={row} now={now} /> : null}
      <ManyNote row={row} />
      <TermAnswer row={row} place="row" onShown={setAnswering} />
    </li>
  );
}, sameProps);
