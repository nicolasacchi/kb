// TERMUI — the Now tab's graphic block: where the session's time went, how
// full its context is, what it cost, the working/waiting split, tokens, turn
// timings and the recent tool trail. It only DRAWS the model in pulseView.ts
// with the chart kit: no fetch, no timer (the tab's tick arrives as
// `nowUnix`), no terminal bytes. Every chart is named in words, every block
// says how fresh it is, and every session string is a text node.

import { memo, useMemo, type ReactElement, type ReactNode } from "react";
import type { LiveStatusRow } from "../../../api/generated/LiveStatusRow";
import type { SessionCard } from "../../../api/sessions";
import { Meter, RingGauge, Sparkline, StackedBar, StateRibbon, TickTrail } from "../../charts";
import { usePulse } from "../../pulse/usePulse";
import { buildPulseView, PULSE_EMPTY, type BarView, type MeterView, type PulseSegment, type PulseView } from "./pulseView";
import "./nowPulse.css";

function Block({
  id,
  title,
  fresh,
  wide,
  children,
}: {
  id: string;
  title: string;
  fresh: string;
  wide?: boolean;
  children: ReactNode;
}): ReactElement {
  return (
    <div className="kb-nowpulse__block" data-testid={`pulse-${id}`} data-wide={wide ? "" : undefined}>
      <header className="kb-nowpulse__head">
        <h3 className="kb-nowpulse__h">{title}</h3>
        <span className="kb-nowpulse__fresh" data-testid={`pulse-fresh-${id}`}>
          {fresh}
        </span>
      </header>
      {children}
    </div>
  );
}

/**
 * The bar's legend with the view's own wording of each value (a duration, a
 * compact token count). It wears the chart kit's legend classes, so a swatch
 * takes its colour from the segment's tone exactly as the kit's own legend does.
 */
function Legend({ segments }: { segments: readonly PulseSegment[] }): ReactElement {
  return (
    <ul className="kb-chart kb-chart__legend" role="list">
      {segments.map((s) => (
        <li key={s.id} className="kb-chart__entry" data-tone={s.tone}>
          <span className="kb-chart__swatch" aria-hidden="true" />
          <span className="kb-chart__word">{s.word}</span> <span className="kb-chart__count">{s.text}</span>
        </li>
      ))}
    </ul>
  );
}

function Bar({ bar }: { bar: BarView }): ReactElement | null {
  if (bar.segments.length === 0) return null;
  return (
    <>
      <StackedBar segments={bar.segments} label={bar.label} />
      <Legend segments={bar.segments} />
    </>
  );
}

/** One `word | meter | reading` row; the meter's name already says both, so the visible copy is not announced twice. */
function MeterRow({ m }: { m: MeterView }): ReactElement {
  return (
    <div className="kb-nowpulse__meter" data-testid={`pulse-meter-${m.id}`}>
      <span className="kb-nowpulse__name" aria-hidden="true">
        {m.name}
      </span>
      <Meter value={m.value} label={m.label} tone={m.tone} />
      <span className="kb-nowpulse__num" aria-hidden="true">
        {m.text}
      </span>
    </div>
  );
}

/** The drawn block for an already built view (the seam the tests and any other host use). */
export function NowPulseView({ view }: { view: PulseView }): ReactElement {
  if (view.empty) {
    return (
      <section className="kb-nowpulse" data-testid="now-pulse" aria-label="Session pulse" data-empty="">
        <p className="kb-nowpulse__none" data-testid="pulse-empty">
          {PULSE_EMPTY}
        </p>
      </section>
    );
  }
  const { ribbon, context, cost, time, tokens, turns, tools } = view;
  // Context and cost share a row when both exist; a lone one takes the full width.
  const lone = !(context && cost);
  return (
    <section className="kb-nowpulse" data-testid="now-pulse" aria-label="Session pulse">
      {ribbon ? (
        <Block id="ribbon" title="Run state" fresh={ribbon.fresh} wide>
          <StateRibbon spans={ribbon.spans} from={ribbon.from} to={ribbon.to} label={ribbon.label} />
          <div className="kb-nowpulse__cap">
            <span data-testid="pulse-window">{ribbon.window}</span>
            {/* The ribbon's key: each state's swatch takes the kit's own `data-run` colour, the word and share stay text. */}
            <ul className="kb-chart kb-chart__legend" role="list" data-testid="pulse-shares">
              {ribbon.shares.map((s) => (
                <li key={s.run} className="kb-chart__entry" data-run={s.run} data-testid="pulse-share">
                  <span className="kb-chart__swatch" aria-hidden="true" />
                  {s.text}
                </li>
              ))}
            </ul>
          </div>
        </Block>
      ) : null}
      {context ? (
        <Block id="context" title={context.text} fresh={context.fresh} wide={lone}>
          <div className="kb-nowpulse__row">
            <RingGauge value={context.pct} label={context.label} size={48} tone={context.tone}>
              {context.inside}
            </RingGauge>
            {context.spark ? (
              <Sparkline values={context.spark} label={context.sparkLabel} width={56} tone={context.tone} min={0} max={100} />
            ) : null}
          </div>
          {context.nearLimit ? (
            <p className="kb-nowpulse__note" data-testid="pulse-context-limit">
              near the limit
            </p>
          ) : null}
        </Block>
      ) : null}
      {cost ? (
        <Block id="cost" title={cost.text} fresh={cost.fresh} wide={lone}>
          {cost.spark ? <Sparkline values={cost.spark} label={cost.sparkLabel} /> : null}
          {cost.rate ? (
            <p className="kb-nowpulse__note" data-testid="pulse-cost-rate">
              {cost.rate}
            </p>
          ) : null}
        </Block>
      ) : null}
      {time ? (
        <Block id="time" title="Time split" fresh={time.fresh} wide>
          <Bar bar={time} />
        </Block>
      ) : null}
      {tokens ? (
        <Block id="tokens" title="Tokens" fresh={tokens.fresh} wide>
          <Bar bar={tokens} />
          {tokens.cacheHit ? (
            <div className="kb-nowpulse__meters">
              <MeterRow m={tokens.cacheHit} />
            </div>
          ) : null}
        </Block>
      ) : null}
      {turns ? (
        <Block id="turns" title="Turn times" fresh={turns.fresh} wide>
          {turns.meters.length > 0 ? (
            <div className="kb-nowpulse__meters">
              {turns.meters.map((m) => (
                <MeterRow key={m.id} m={m} />
              ))}
            </div>
          ) : null}
          <p className="kb-nowpulse__note" data-testid="pulse-turns-counts">
            {turns.counts}
          </p>
        </Block>
      ) : null}
      {tools ? (
        <Block id="tools" title="Tool trail" fresh={tools.fresh} wide>
          <TickTrail ticks={tools.ticks} label={tools.label} />
          <p className="kb-nowpulse__note" data-testid="pulse-tools-last">
            {tools.last}
          </p>
        </Block>
      ) : null}
    </section>
  );
}

export interface NowPulseProps {
  /** The VERIFIED session bound to this terminal (the host never mounts the block for a presumed one). */
  sid: string;
  row: LiveStatusRow | null;
  card: SessionCard | null;
  /** The tab's own tick, unix seconds. */
  nowUnix: number;
}

/**
 * Subscribes to the session's pulse here, so a new reading redraws this block and not the whole tab;
 * memoised, so the tab's other sections (the board, the other terminals) redraw no chart. The
 * ribbon ends at `nowUnix`: a poll that only confirms the state draws nothing past it.
 */
export const NowPulse = memo(function NowPulse({ sid, row, card, nowUnix }: NowPulseProps): ReactElement {
  const pulse = usePulse(sid, nowUnix);
  const view = useMemo(() => buildPulseView({ pulse, row, card, nowUnix }), [pulse, row, card, nowUnix]);
  return <NowPulseView view={view} />;
});
