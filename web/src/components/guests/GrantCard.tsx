// GSPA1 — one card per key. A title line (label, id, a state chip, and for a
// paused key by whom and why) and FOUR plain blocks with fixed headings: what
// the key can reach, what it did, what left this machine, when it ends. Pause
// is one tap with no confirm; Resume asks nothing either but is disabled with
// its caption unless this browser session is admitted. "Revoke" is not a
// button: it is a copyable `kb guest revoke <id>` line.

import type { GuestGrant, GuestOverview } from "../../api/guest";
import { pauseGuest, resumeGuest } from "../../api/guest";
import type { GuestActions } from "../../hooks/useGuestActions";
import { displayName } from "../../terminal/files/displayName";
import {
  agoText,
  bytesText,
  cardControl,
  dateText,
  endsText,
  grantChip,
  lastCallText,
  meterPct,
  pauseLine,
  reachRows,
  revokeCommand,
} from "../../lib/guestBoard";
import { CopyLine } from "./CopyLine";

export interface GrantCardProps {
  grant: GuestGrant;
  overview: GuestOverview;
  admitted: boolean;
  actions: GuestActions;
  now: number;
}

function Meter({ label, used, cap, text }: { label: string; used: number; cap: number; text: string }) {
  const pct = meterPct(used, cap);
  return (
    <div className="kb-guests__meter-row">
      <span className="kb-guests__meter-label">{label}</span>
      <div
        className={`kb-guests__meter${pct >= 100 ? " is-full" : ""}`}
        role="meter"
        aria-label={label}
        aria-valuemin={0}
        aria-valuemax={Math.max(cap, used, 1)}
        aria-valuenow={used}
        aria-valuetext={text}
      >
        <span className="kb-guests__meter-fill" style={{ inlineSize: `${pct}%` }} />
      </div>
      <span className="kb-guests__meter-text">{text}</span>
    </div>
  );
}

/** Why the card says "paused": its own mark, else the global one, else the unreadable ledger. */
function pausedLine(g: GuestGrant, o: GuestOverview): string | null {
  if (!g.effective_paused || g.state !== "live") return null;
  if (g.paused !== null) return pauseLine(g.paused);
  if (o.paused_all !== null) return `${pauseLine(o.paused_all)} (every key)`;
  if (o.ledger_unreadable !== null) return "paused: the record of pauses cannot be read";
  return "paused";
}

export function GrantCard({ grant: g, overview, admitted, actions, now }: GrantCardProps) {
  const chip = grantChip(g);
  const control = cardControl(g, overview, admitted);
  const key = `${control.kind}:${g.id}`;
  const err = actions.error(`pause:${g.id}`) ?? actions.error(`resume:${g.id}`);
  const why = pausedLine(g, overview);
  const rows = reachRows(g, overview.blocked);
  const revoke = g.state === "revoked" ? null : revokeCommand(g.id);
  const s = g.stats24h;
  const capId = `kb-guests-cap-${g.id}`;
  const label = displayName(g.label);
  return (
    <li className="kb-guests__card" data-testid="guests-card" data-grant-id={g.id} data-chip={chip}>
      <header className="kb-guests__card-head">
        <h3 className="kb-guests__card-title">{label}</h3>
        <span className="kb-guests__id">{displayName(g.id)}</span>
        <span className={`kb-guests__chip kb-guests__chip--${chip.replace(" ", "-")}`} data-testid="guests-chip">
          {chip}
        </span>
        {why !== null && (
          <span className="kb-guests__why" data-testid="guests-paused-why">
            {why}
          </span>
        )}
      </header>

      <div className="kb-guests__blocks">
        <section className="kb-guests__block" aria-labelledby={`${capId}-reach`} data-testid="guests-block-reach">
          <h4 id={`${capId}-reach`} className="kb-guests__block-h">
            CAN REACH
          </h4>
          {rows.length === 0 ? (
            <p className="kb-guests__line">No corpus is named by this key.</p>
          ) : (
            <ul className="kb-guests__plain">
              {rows.map((r) => (
                <li key={r.name} data-reaches={r.reaches}>
                  {r.reaches ? (
                    <span className="kb-guests__mono">{displayName(r.name)}</span>
                  ) : (
                    <>
                      <s className="kb-guests__mono">{displayName(r.name)}</s>
                      <span className="kb-guests__why"> cannot be reached: {r.why}</span>
                    </>
                  )}
                </li>
              ))}
            </ul>
          )}
          <p className="kb-guests__line">{g.drop ? "May file drops." : "May not file drops."}</p>
        </section>

        <section className="kb-guests__block" aria-labelledby={`${capId}-did`} data-testid="guests-block-did">
          <h4 id={`${capId}-did`} className="kb-guests__block-h">
            DID
          </h4>
          <p className="kb-guests__line" data-testid="guests-last-call">
            {lastCallText(g, overview.log_floor_at, now)}
          </p>
          <p className="kb-guests__sub">Last 24 hours</p>
          <dl className="kb-guests__stats">
            <div>
              <dt>calls</dt>
              <dd>{s.calls}</dd>
            </div>
            <div>
              <dt>reads</dt>
              <dd>{s.reads}</dd>
            </div>
            <div>
              <dt>searches</dt>
              <dd>{s.searches}</dd>
            </div>
            <div>
              <dt>lists</dt>
              <dd>{s.lists}</dd>
            </div>
            <div>
              <dt>refused</dt>
              <dd>{s.refusals}</dd>
            </div>
            <div>
              <dt>throttled</dt>
              <dd>{s.throttled}</dd>
            </div>
          </dl>
        </section>

        <section className="kb-guests__block" aria-labelledby={`${capId}-left`} data-testid="guests-block-left">
          <h4 id={`${capId}-left`} className="kb-guests__block-h">
            LEFT THIS MACHINE
          </h4>
          <Meter
            label="Data sent today"
            used={g.budget.bytes.used}
            cap={g.budget.bytes.cap}
            text={`${bytesText(g.budget.bytes.used)} / ${bytesText(g.budget.bytes.cap)}`}
          />
          <Meter
            label="Documents read today"
            used={g.budget.docs.used}
            cap={g.budget.docs.cap}
            text={`${g.budget.docs.used} / ${g.budget.docs.cap}`}
          />
          <p className="kb-guests__sub">Networks it called from</p>
          {g.networks.length === 0 ? (
            <p className="kb-guests__line">None seen in the window the log holds.</p>
          ) : (
            <ul className="kb-guests__plain" data-testid="guests-networks">
              {g.networks.map((n) => (
                <li key={n.net}>
                  <span className="kb-guests__mono">{displayName(n.net)}</span>: seen since {dateText(n.first_at, now)}, last{" "}
                  {agoText(n.last_at, now)}
                </li>
              ))}
            </ul>
          )}
        </section>

        <section className="kb-guests__block" aria-labelledby={`${capId}-ends`} data-testid="guests-block-ends">
          <h4 id={`${capId}-ends`} className="kb-guests__block-h">
            ENDS
          </h4>
          <p className="kb-guests__line" data-testid="guests-ends">
            {endsText(g, now)}
          </p>
          {revoke !== null && (
            <>
              <p className="kb-guests__sub">To revoke it, run this in a terminal</p>
              <CopyLine command={revoke} label={`Copy the command that revokes ${label}`} />
            </>
          )}
        </section>
      </div>

      {control.kind !== "none" && (
        <footer className="kb-guests__card-foot">
          <button
            type="button"
            className="kb-guests__btn"
            disabled={control.disabled || actions.busy(key)}
            aria-describedby={control.caption !== null ? `${capId}-note` : undefined}
            data-testid={control.kind === "pause" ? "guests-pause" : "guests-resume"}
            onClick={() =>
              void actions.run(key, () => (control.kind === "pause" ? pauseGuest(g.id) : resumeGuest(g.id)))
            }
          >
            {control.kind === "pause" ? "Pause" : "Resume"}
          </button>
          {control.caption !== null && (
            <p id={`${capId}-note`} className="kb-guests__caption" role="note" data-testid="guests-card-caption">
              {control.caption}
            </p>
          )}
          {err && (
            <p className="kb-guests__err" role="alert" data-testid="guests-card-error">
              {err}
            </p>
          )}
        </footer>
      )}
    </li>
  );
}

export default GrantCard;
