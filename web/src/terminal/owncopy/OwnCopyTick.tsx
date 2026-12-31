// The tick "Work in a separate copy", and under it, once it is set, what will be made.

import { useId, type ReactElement } from "react";
import { BUSY, leftBehind, planLine, STAYS, TICK, TOO_OLD, TRUST } from "./ownCopy";
import type { OwnCopy } from "./useOwnCopy";

export interface OwnCopyTickProps {
  of: OwnCopy;
  /** Another session runs in this project. */
  busy: boolean;
  /** The tool may ask about the folder before anything else. */
  mayAsk: boolean;
}

export function OwnCopyTick({ of, busy, mayAsk }: OwnCopyTickProps): ReactElement | null {
  const id = useId();
  if (!of.offered) {
    return of.tooOld ? (
      <p className="kb-launch__lead" data-testid="launch-copy-old">
        {TOO_OLD}
      </p>
    ) : null;
  }
  const left = of.plan === undefined ? null : leftBehind(of.plan, of.cwd);
  return (
    <div className="kb-launch__renderer" data-testid="launch-copy">
      {busy && <p className="kb-launch__lead">{BUSY}</p>}
      <label className="kb-launch__check">
        <input type="checkbox" data-testid="launch-copy-on" checked={of.on} aria-describedby={of.on ? id : undefined} onChange={(e) => of.setOn(e.target.checked)} />
        <span>{TICK}</span>
      </label>
      {of.on && (
        <>
          <div id={id} data-testid="launch-copy-note">
            <p className="kb-launch__lead" data-testid="launch-copy-line">
              {copyLine(of)}
            </p>
            {of.made === null && left !== null && <p className="kb-launch__lead">{left}</p>}
            <p className="kb-launch__lead">{STAYS}</p>
            {mayAsk && <p className="kb-launch__lead">{TRUST}</p>}
          </div>
          <label className="kb-launch__field">
            <span>Name of the copy (optional)</span>
            <input type="text" autoCapitalize="off" autoCorrect="off" spellCheck={false} maxLength={100} data-testid="launch-copy-name" value={of.name} onChange={(e) => of.setName(e.target.value)} />
          </label>
        </>
      )}
    </div>
  );
}

/** What starts where, in one line. */
export function copyLine(of: OwnCopy): string {
  if (of.made !== null) return `The copy ${of.made.branch ?? ""} is there. The session starts in it.`;
  return of.plan === undefined ? "It is not known now whether a copy can be made." : planLine(of.plan);
}
