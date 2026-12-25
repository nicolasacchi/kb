// How much of each plan is used: the strip of the Terminals page and the line of the launch dialog.
// Both draw the same `LimitLine`; the terminal header says the same words in a status chip
// (`useLimitChip`), because its bar measures and folds chips.
//
// The state is a word first; the mark's shape, the bar and the colour repeat it. The strip's row has
// one fixed height and keeps its place while the first answer is on its way (from the second visit
// on: until then nobody knows whether this daemon has anything to say), so the list under it stays.

import { useEffect, useId, useRef, useState, type ReactElement } from "react";
import { Icon } from "@kb/ui/icons";
import type { UsageLimitsReply } from "../../api/generated/UsageLimitsReply";
import type { UsageWindow } from "../../api/generated/UsageWindow";
import { useIsMobile } from "../../hooks/useIsMobile";
import { useNowTick } from "../../hooks/useNowTick";
import { Meter, type Tone } from "../charts";
import { planProvider } from "../harnessCaps";
import type { HubRow } from "../hub/termHub";
import {
  REASON_WORDS,
  asOfWords,
  hasSomething,
  isOld,
  leadingWindow,
  levelOf,
  liveWindows,
  planName,
  planOf,
  resetWords,
  usedWords,
  type LimitLevel,
} from "./limitsModel";
import { RefreshButton } from "./RefreshButton";
import { useUsageLimits } from "./useUsageLimits";
import { WhoUsed } from "./WhoUsed";
import "./planLimits.css";

const TONE: Readonly<Record<LimitLevel, Tone>> = { ok: "accent", nearly: "warn", "used-up": "err" };
const MARK = { ok: Icon.Check, nearly: Icon.Warn, "used-up": Icon.Stop } as const;

/** One window in one line. `dated` also says when the figure was read, however new it is. */
function LimitLine({ name, w, now, dated = false }: { name: string; w: UsageWindow; now: number; dated?: boolean }): ReactElement {
  const level = levelOf(w);
  const Mark = MARK[level];
  const reset = resetWords(w, now);
  return (
    <span className="kb-limit" data-testid="plan-limit" data-level={level}>
      <span className="kb-limit__mark" aria-hidden="true">
        <Mark width={14} height={14} />
      </span>
      <span className="kb-limit__name">{name}</span>
      <span className="kb-limit__bar">
        <Meter decorative value={level === "used-up" ? 100 : w.used_pct} tone={TONE[level]} />
      </span>
      <span className="kb-limit__words">{usedWords(w)}</span>
      {reset !== null ? <span className="kb-limit__more">{reset}</span> : null}
      {dated || isOld(w, now) ? <span className="kb-limit__more">{asOfWords(w, now)}</span> : null}
    </span>
  );
}

// Whether the last answer in this browser drew something: the next visit keeps the place for it.
const SEEN_KEY = "kb-term-limits-seen";
function lastTimeShown(): boolean {
  try {
    return localStorage.getItem(SEEN_KEY) === "1";
  } catch {
    return false;
  }
}
function rememberShown(shown: boolean): void {
  try {
    if (shown) localStorage.setItem(SEEN_KEY, "1");
    else localStorage.removeItem(SEEN_KEY);
  } catch {
    // A browser without storage only loses the kept place.
  }
}

/** Open "Who used it" for one plan, or for all (null). */
type AskWho = (provider: string | null, opener: HTMLElement) => void;

function AllPlans({ reply, now, onWho }: { reply: UsageLimitsReply; now: number; onWho: AskWho }): ReactElement {
  return (
    <>
      {reply.plans.map((plan, i) => {
        const windows = liveWindows(plan, now);
        return windows.length === 0 ? null : (
          <div key={`${plan.provider}:${i}`} data-testid="plan-limits-plan" data-provider={plan.provider}>
            <div className="kb-limits__planrow">
              <h2 className="kb-limits__plan">{planName(plan)}</h2>
              <button
                type="button"
                className="kb-limits__btn"
                data-testid="plan-limits-who-plan"
                aria-label={`Who used it: ${planName(plan)}`}
                onClick={(e) => onWho(plan.provider, e.currentTarget)}
              >
                Who used it
              </button>
            </div>
            <ul className="kb-limits__windows">
              {windows.map((w, n) => (
                <li key={`${w.window}:${n}`}>
                  <LimitLine name={w.label} w={w} now={now} dated />
                </li>
              ))}
            </ul>
          </div>
        );
      })}
    </>
  );
}

const NO_ROWS: readonly HubRow[] = [];

/** The Terminals page's strip. `now` is the page's own clock, in milliseconds; `rows` are its terminals. */
export function PlanLimitsStrip({ now: nowMs, rows = NO_ROWS }: { now: number; rows?: readonly HubRow[] }): ReactElement | null {
  const { reply, failed, busy, refresh } = useUsageLimits({ poll: true });
  const [open, setOpen] = useState(false);
  const [keepPlace] = useState(lastTimeShown);
  const [who, setWho] = useState<{ provider: string | null } | null>(null);
  const whoOpener = useRef<HTMLElement | null>(null);
  const phone = useIsMobile();
  const regionId = useId();
  const whoId = useId();
  const askWho: AskWho = (provider, opener) => {
    whoOpener.current = opener;
    setWho({ provider });
  };
  const closeWho = (): void => {
    setWho(null);
    // The sheet gives the focus back itself; the panel's Close button goes with the panel.
    if (!phone) whoOpener.current?.focus();
  };
  const shown = reply === undefined ? null : hasSomething(reply);
  useEffect(() => {
    if (shown !== null) rememberShown(shown);
  }, [shown]);

  const now = Math.floor(nowMs / 1000);
  if (reply === undefined && !failed) {
    return keepPlace ? (
      <section className="kb-limits" data-testid="plan-limits" data-state="loading" aria-label="Plan limits" aria-busy="true">
        <div className="kb-limits__row">
          <span className="kb-limits__note">Reading the plan limits</span>
        </div>
      </section>
    ) : null;
  }
  if (reply !== undefined && !hasSomething(reply)) return null;

  const lines = (reply?.plans ?? []).flatMap((plan, i) => {
    const w = leadingWindow(plan, now);
    return w === null ? [] : [{ key: `${plan.provider}:${i}`, name: planName(plan), w }];
  });
  if (reply === undefined || lines.length === 0) {
    let why = "No plan with limits is signed in on the host.";
    if (reply === undefined) why = "The daemon did not answer.";
    else if (reply.reason !== null) why = REASON_WORDS[reply.reason];
    return (
      <section className="kb-limits" data-testid="plan-limits" data-state="unavailable" aria-label="Plan limits">
        <div className="kb-limits__row">
          <span className="kb-limits__note">Plan limits not available. {why}</span>
          <RefreshButton busy={busy} onClick={refresh} testId="plan-limits-refresh" />
        </div>
      </section>
    );
  }
  const providers = [...new Set(reply.plans.map((p) => p.provider))];
  return (
    <section className="kb-limits" data-testid="plan-limits" data-state="ready" aria-label="Plan limits">
      <div className="kb-limits__row">
        {/* More plans than fit scroll sideways in the one line; opened, the strip shows them all. */}
        <ul className="kb-limits__line" tabIndex={0} aria-label="Fullest limit of each plan">
          {lines.map((l) => (
            <li key={l.key}>
              <LimitLine name={l.name} w={l.w} now={now} />
            </li>
          ))}
        </ul>
        <button
          type="button"
          className="kb-limits__btn"
          data-testid="plan-limits-who"
          aria-expanded={who !== null}
          aria-controls={who !== null && !phone ? whoId : undefined}
          // With one plan in the strip it is the one meant; with several, all of them.
          onClick={(e) => (who !== null ? closeWho() : askWho(providers.length === 1 ? providers[0] : null, e.currentTarget))}
        >
          Who used it
        </button>
        <button
          type="button"
          className="kb-limits__btn"
          data-testid="plan-limits-toggle"
          aria-expanded={open}
          aria-controls={open ? regionId : undefined}
          onClick={() => setOpen((v) => !v)}
        >
          <Icon.Chevron aria-hidden="true" width={14} height={14} className={open ? "kb-limits__chev is-open" : "kb-limits__chev"} />
          <span>{open ? "Less" : "All limits"}</span>
        </button>
      </div>
      {open ? (
        <div className="kb-limits__all" id={regionId} data-testid="plan-limits-all">
          <AllPlans reply={reply} now={now} onWho={askWho} />
          <div className="kb-limits__foot">
            <RefreshButton busy={busy} onClick={refresh} testId="plan-limits-refresh" />
            <span className="kb-limits__note">
              {failed ? "The last read failed. " : ""}
              {reply.reason !== null ? `Not all are up to date. ${REASON_WORDS[reply.reason]} ` : ""}
              The host asks for new figures at most every 5 minutes.
            </span>
          </div>
        </div>
      ) : null}
      {who !== null ? (
        // Asked again for another plan, it starts from that plan.
        <WhoUsed key={who.provider ?? ""} first={who.provider} strip={providers} rows={rows} phone={phone} id={whoId} onClose={closeWho} />
      ) : null}
    </section>
  );
}

/** The launch dialog's line: the plan the chosen agent runs on. The line keeps its height, whatever is chosen. */
export function LaunchPlanLimit({ harness }: { harness: string }): ReactElement | null {
  const { reply } = useUsageLimits();
  const [keepPlace] = useState(lastTimeShown);
  const now = Math.floor(useNowTick() / 1000);
  if (reply === undefined ? !keepPlace : reply === null || reply.plans.length === 0) return null;
  const provider = planProvider(harness, undefined);
  const plan = reply && provider !== null ? planOf(reply, harness, provider) : null;
  const w = plan === null ? null : leadingWindow(plan, now);
  return (
    <p className="kb-limits__launch" data-testid="launch-limit">
      {plan !== null && w !== null ? <LimitLine name={planName(plan)} w={w} now={now} /> : null}
    </p>
  );
}
