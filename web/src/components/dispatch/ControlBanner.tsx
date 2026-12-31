// DISP24 - the control banner: who is doing what to THIS session. Shown in a
// session's terminal view and on its session page. For the acts addressed to
// the session (in flight, newest first, at most three; an answered permission
// request is over, a message that arrived stays a minute) it shows the daemon's
// own one-line `text`, the state and the age; when the session is hands-off, or
// dispatch is paused, it says so beside the button that undoes it.
//
// It renders NOTHING (no DOM node) when `GET /api/dispatch` does not answer
// 200 (dispatch off, denied, loading, error), and nothing when there is
// nothing to show and the session is neither hands-off nor paused, so a daemon
// with `[dispatch]` off keeps its DOM. Mutations go through the board's own
// operator routes and hook, with the terminal intent header; no state is
// guessed: the row changes when the `dispatch.updated` re-read lands (#23).
// Daemon text is rendered as React text nodes only.

import { Link } from "react-router-dom";
import { setHandsOff, setPaused } from "../../api/dispatch";
import { useDispatchActions } from "../../hooks/useDispatchActions";
import { useDispatchEnabled, useDispatchPolicy, useSessionActs } from "../../hooks/useDispatch";
import { useIdentity } from "../../hooks/useArtifactHost";
import { useNowTick } from "../../hooks/useNowTick";
import { boardHref, READ_ONLY_TEXT, stateTone } from "../../lib/dispatchBoard";
import { relativeAge } from "../../lib/time";
import "../../styles/dispatch.css";

/** The most act lines the banner shows; the rest sit behind the "+N more" link. */
export const BANNER_MAX_ACTS = 3;

export function ControlBanner({ sid, phone = false }: { sid: string; phone?: boolean }) {
  const enabled = useDispatchEnabled();
  const policy = useDispatchPolicy(enabled);
  const now = useNowTick();
  const acts = useSessionActs(sid, enabled, now);
  const identity = useIdentity();
  const actions = useDispatchActions();

  const handsOff = policy?.hands_off.includes(sid) === true;
  const paused = policy?.paused === true;
  if (!enabled || (acts.length === 0 && !handsOff && !paused)) return null;

  // The operator routes ride the terminal-tier gate: without that tier admitted for this caller the
  // buttons read disabled, with the board's own wording.
  const canAct = identity?.terminal_admitted === true;
  const shown = acts.slice(0, BANNER_MAX_ACTS);
  const more = acts.length - shown.length;
  const handsKey = `hands:${sid}`;
  const handsErr = actions.error(handsKey);
  const pauseErr = actions.error("pause");
  const offersHandsOff = !handsOff && acts.length > 0;

  return (
    <section
      className={`kb-ctlbanner${phone ? " kb-ctlbanner--phone" : ""}`}
      aria-label="Control of this session"
      data-testid="control-banner"
    >
      {paused && (
        <p className="kb-ctlbanner__line kb-ctlbanner__line--paused" data-testid="control-paused">
          <span>Dispatch is paused</span>
          <button
            type="button"
            className="kb-dispatch__btn"
            disabled={!canAct || policy === null || actions.busy("pause")}
            onClick={() => void actions.run("pause", () => setPaused(false))}
          >
            Resume
          </button>
        </p>
      )}
      {handsOff && (
        <p className="kb-ctlbanner__line kb-ctlbanner__line--handsoff" data-testid="control-handsoff">
          <span>Hands-off: agents cannot send to this session</span>
          <button
            type="button"
            className="kb-dispatch__btn"
            disabled={!canAct || actions.busy(handsKey)}
            onClick={() => void actions.run(handsKey, () => setHandsOff(sid, false))}
          >
            Allow again
          </button>
        </p>
      )}
      {shown.length > 0 && (
        <ul className="kb-ctlbanner__acts" aria-label="Acts addressed to this session">
          {shown.map((a) => (
            <li key={a.id} className="kb-ctlbanner__act" data-testid="control-act" data-act-id={a.id}>
              <span className="kb-ctlbanner__text">{a.text}</span>
              <span
                className={`kb-dispatch__state kb-dispatch__state--${stateTone(a.state)}`}
                data-testid="control-act-state"
              >
                {a.state}
              </span>
              <span className="kb-dispatch__age">{relativeAge(a.at, now)}</span>
            </li>
          ))}
        </ul>
      )}
      {more > 0 && (
        <Link className="kb-ctlbanner__more" to={boardHref({ session: sid })} data-testid="control-more">
          +{more} more
        </Link>
      )}
      {offersHandsOff && (
        <button
          type="button"
          className="kb-dispatch__btn kb-dispatch__btn--quiet"
          disabled={!canAct || policy === null || actions.busy(handsKey)}
          onClick={() => void actions.run(handsKey, () => setHandsOff(sid, true))}
        >
          Hands-off
        </button>
      )}
      {(handsOff || paused || offersHandsOff) && !canAct && (
        <p className="kb-dispatch__hint" role="note" data-testid="control-readonly">
          {READ_ONLY_TEXT}
        </p>
      )}
      {(handsErr || pauseErr) && (
        <p className="kb-dispatch__err" role="alert" data-testid="control-error">
          {handsErr ?? pauseErr}
        </p>
      )}
    </section>
  );
}

export default ControlBanner;
