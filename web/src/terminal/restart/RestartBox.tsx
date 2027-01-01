// What the last restart of the machine closed, above the projects of the Terminals page: one press brings all of it
// back, or the terminals he picks, and the button of each row brings back that one. The same buttons then tell those
// that stopped in the middle to go on. Nothing here is a menu, and nothing moves: a row that is back says so and
// keeps its place until he presses "Done".
//
// The daemon opens them one after the other, whoever looks: the page only asks, and may be left.

import { useId, useState, type ReactElement, type ReactNode } from "react";
import { useNavigate } from "react-router-dom";
import { hasToolMark, ToolMark } from "@kb/ui/ToolMark";
import { Icon } from "@kb/ui/icons";
import type { TermRestartRound } from "../../api/generated/TermRestartRound";
import { RestartRow, RestartRows } from "../hub/RestartRow";
import { buildHubUrl, FROM_HUB_STATE, type HubRow } from "../hub/termHub";
import { RestartedDetails } from "./RestartedDetails";
import { RestartHead } from "./RestartHead";
import {
  actOf,
  allAct,
  chipsOf,
  groupCounts,
  groupRows,
  headOf,
  inChip,
  leftOf,
  lineText,
  NO_PLACES,
  standOf,
  type BoxRow,
  type Chip,
  type HeldPlaces,
} from "./restartModel";
import { useRestartPress, useSettled } from "./useRestart";
import "./restart.css";

// Kept while this page load lives, so Back from a terminal finds the box as it was left.
let kept: { round: string; places: HeldPlaces; open: ReadonlySet<string>; chip: Chip } = { round: "", places: NO_PLACES, open: new Set(), chip: "all" };

/** For tests: a page load starts from nothing. */
export function resetRestartBox(): void {
  kept = { round: "", places: NO_PLACES, open: new Set(), chip: "all" };
}

/** The rows of the list that the round names, in its order. One that he removed is in neither. */
export function boxRows(round: TermRestartRound, all: readonly HubRow[]): BoxRow[] {
  const by = new Map(all.map((r) => [r.term.id, r]));
  return round.rows.flatMap((at) => {
    const row = by.get(at.id);
    return row === undefined ? [] : [{ row, at }];
  });
}

const sessionOf = ({ row }: BoxRow): string | null => row.term.session_id ?? row.term.ended?.resume.resume_sid ?? null;

export interface RestartBoxProps {
  round: TermRestartRound;
  rows: readonly BoxRow[];
  /** The terminals of this window's project or group: they stand first. */
  inside: ReadonlySet<string>;
  freeBytes: number | null;
  now: number;
  phone: boolean;
  /** The box is about to go: something else takes the focus. */
  onGone: () => void;
  /** Under the list. */
  foot?: ReactNode;
}

export function RestartBox({ round, rows, inside, freeBytes, now, phone, onGone, foot }: RestartBoxProps): ReactElement {
  const titleId = useId();
  const key = `${round.seen_unix}`;
  if (kept.round !== key) {
    resetRestartBox();
    kept.round = key;
  }
  const { press, failure } = useRestartPress();
  const [chip, setChip] = useState<Chip>(kept.chip);
  const [open, setOpen] = useState<ReadonlySet<string>>(kept.open);
  const [chosen, setChosen] = useState<ReadonlySet<string> | null>(null);
  const flip = (set: ReadonlySet<string>, id: string): ReadonlySet<string> => {
    const next = new Set(set);
    if (!next.delete(id)) next.add(id);
    return next;
  };

  const placed = groupRows(rows, inside, kept.places);
  kept.places = placed.held;
  const ordered = placed.groups.flatMap((g) => g.rows);
  const shown = ordered.filter((r) => inChip(r, chip));
  const all = allAct(round, shown, chip !== "all", chosen);
  const done = (): void => {
    void press("done").then(onGone);
  };
  const onAll = (): void => {
    if (all.kind === "done") done();
    else if (all.kind === "reopen" || all.kind === "go-on") void press(all.kind, all.ids);
  };
  const isIdle = all.kind !== "wait" && all.kind !== "done";

  return (
    <section className={`kb-rbox${phone ? " kb-rbox--phone" : ""}`} data-testid="restart-box" aria-labelledby={titleId}>
      <RestartHead
        titleId={titleId}
        head={headOf(round, rows, freeBytes, now)}
        failure={failure}
        rows={ordered}
        all={all}
        onAll={onAll}
        choosing={chosen !== null}
        onChoosing={() => setChosen(chosen === null ? new Set() : null)}
        leave={isIdle ? { label: leftOf(rows) > 0 ? "Not now" : "Done", onPress: done } : null}
      />
      <div className="kb-rbox__chips" role="group" aria-label="Show">
        {chipsOf(rows).map((c) => (
          <button
            key={c.id}
            type="button"
            className={`kb-rbox__chip${chip === c.id ? " is-on" : ""}`}
            data-testid="restart-chip"
            aria-pressed={chip === c.id}
            onClick={() => {
              const next = chip === c.id ? "all" : c.id;
              kept.chip = next;
              setChip(next);
            }}
          >
            {c.label} <b>{c.n}</b>
          </button>
        ))}
      </div>
      <RestartRows>
        {placed.groups.map((g) => {
          const mine = g.rows.filter((r) => inChip(r, chip));
          if (mine.length === 0) return null;
          const Mark = g.named ? Icon.Group : Icon.Folder;
          const isWhole = chosen !== null && mine.every((r) => chosen.has(r.at.id));
          return (
            <section key={g.key} className="kb-rbox__group" data-testid="restart-group" aria-label={g.name}>
              <div className="kb-rbox__grouphead">
                <Mark aria-hidden="true" width={16} height={16} />
                <h3 dir="auto">{g.name}</h3>
                <span className="kb-rbox__muted">{groupCounts(g.rows)}</span>
                {chosen === null ? null : (
                  <button
                    type="button"
                    className="kb-rbox__btn kb-rbox__pick"
                    aria-label={isWhole ? `Choose none of ${g.name}` : `Choose all ${mine.length} of ${g.name}`}
                    onClick={() => {
                      const next = new Set(chosen);
                      for (const { at } of mine) {
                        if (isWhole) next.delete(at.id);
                        else next.add(at.id);
                      }
                      setChosen(next);
                    }}
                  >
                    {isWhole ? "None" : `All ${mine.length}`}
                  </button>
                )}
              </div>
              <ul className="kb-hub__list">
                {mine.map((r) => (
                  <Row
                    key={r.at.id}
                    box={r}
                    named={g.named}
                    phone={phone}
                    now={now}
                    stoppedUnix={round.stopped_unix ?? round.seen_unix}
                    open={open.has(r.at.id)}
                    onToggle={() => setOpen((kept.open = flip(open, r.at.id)))}
                    choice={chosen === null ? undefined : { on: chosen.has(r.at.id), onChange: () => setChosen(flip(chosen, r.at.id)) }}
                    press={press}
                  />
                ))}
              </ul>
            </section>
          );
        })}
      </RestartRows>
      <div className="kb-rbox__foot">
        <p>Not coming back: commands that ran, pictures you sent, text you had not sent.</p>
        {foot}
      </div>
    </section>
  );
}

function Row({
  box,
  named,
  phone,
  now,
  stoppedUnix,
  open,
  onToggle,
  choice,
  press,
}: {
  box: BoxRow;
  named: boolean;
  phone: boolean;
  now: number;
  stoppedUnix: number;
  open: boolean;
  onToggle: () => void;
  choice: { on: boolean; onChange: () => void } | undefined;
  press: ReturnType<typeof useRestartPress>["press"];
}): ReactElement {
  const navigate = useNavigate();
  const { row, at } = box;
  const { term } = row;
  const sid = sessionOf(box);
  const act = actOf(at, sid);
  const settled = useSettled(act.kind);
  const onPress = (): void => {
    if (!settled()) return;
    if (act.kind === "reopen" || act.kind === "go-on") void press(act.kind, [at.id]);
    else if (act.kind === "open") navigate(buildHubUrl({ id: at.id }), { state: FROM_HUB_STATE });
    else if (act.kind === "read" && sid !== null) navigate(`/sessions/${encodeURIComponent(sid)}`);
  };
  return (
    <RestartRow
      termId={at.id}
      name={row.title}
      pinned={row.pinned}
      tool={term.harness}
      place={named ? row.project : null}
      stand={standOf(at, now)}
      line={lineText(at)}
      phone={phone}
      open={open}
      onToggle={onToggle}
      edge={at.step === "open" ? "whole" : "closed"}
      mark={hasToolMark(term.harness) ? <ToolMark tool={term.harness} /> : undefined}
      choice={choice}
      action={{ label: act.label, onPress, disabled: act.disabled, main: act.kind === "reopen" || act.kind === "go-on" }}
    >
      <RestartedDetails box={box} now={now} stoppedUnix={stoppedUnix} />
    </RestartRow>
  );
}
