// "Move here" on the page of a session that runs outside kb: kb ends it there, after one question, and it goes on in
// a terminal here. Only for Claude Code and omp, only while it is idle, only where `[terminal] move_in` is on.
//
// This stands in the place of the page's one button. The daemon decides whether the session can be moved, and does the
// move by itself: what is here asks, waits and says how it went. The place keeps its height, so nothing below it moves
// when the button comes or goes.

import { useCallback, useEffect, useState, type MouseEvent, type ReactElement, type ReactNode } from "react";
import { useQuery, useQueryClient } from "@tanstack/react-query";
import { Link, useNavigate } from "react-router-dom";
import { fetchTermMove, pressTermMove } from "../api/termMove";
import { TermsApiError, type LaunchBody } from "../api/terms";
import type { TermMoveLast } from "../api/generated/TermMoveLast";
import type { TermMoveWhy } from "../api/generated/TermMoveWhy";
import { LIVE_SESSIONS_KEY } from "../lib/liveSessionsKey";
import { toast } from "../lib/toast";
import { askFocus, pressOf, type Press } from "../terminal/focusIntent";
import { buildHubUrl } from "../terminal/hub/termHub";
import { groupRefusal, moveTo } from "../terminal/groups/groupMoves";
import { joinsWindow } from "../terminal/groups/windowGroup";
import { scopeHere } from "../terminal/hub/scopeHere";
import { useMoveIn } from "../terminal/hub/useMoveIn";
import { withLook } from "../terminal/liveLook";
import { useConfirmOptional } from "./ConfirmProvider";

const LOOK_MS = 10_000;
const MOVING_MS = 1_000;

type Movable = "claude" | "omp";
const movable = (harness: string): harness is Movable => harness === "claude" || harness === "omp";

const WHY: Readonly<Record<TermMoveWhy, string>> = {
  in_use: "It is in use there.",
  not_found: "kb cannot find it.",
  not_sure: "kb could not check it safely.",
  no_room: "There is no room for one more terminal.",
  no_folder: "Its folder is gone.",
  not_saved: "The conversation there is not saved.",
};

/** How a move went, when it did not end in a terminal. */
type Said = Pick<TermMoveLast, "end" | "why">;

export function moveWords({ end, why }: Said): string {
  switch (end) {
    case "nothing":
      return `Nothing was stopped. ${WHY[why ?? "not_sure"]}`;
    case "stopped":
      return "It stopped there. Press Go on.";
    case "still_there":
      return "It has not stopped yet. Look at the other window.";
    default:
      return "kb does not know if it stopped. Look at the other window.";
  }
}

const nothing = (why: TermMoveWhy = "not_sure"): Said => ({ end: "nothing", why });

export function MoveHere({
  sid,
  harness,
  outside,
  open,
  children,
}: {
  /** The whole session, not a part of it. */
  sid: string;
  harness: string;
  /** It runs in none of kb's terminals. */
  outside: boolean;
  /** It runs in one of them now. */
  open: boolean;
  /** What stands here when there is nothing to say about a move. */
  children: ReactNode;
}): ReactElement {
  const moveIn = useMoveIn();
  const qc = useQueryClient();
  const navigate = useNavigate();
  const confirm = useConfirmOptional();
  // The move this page waits for. `press`: it was begun here, so its terminal opens here.
  const [mine, setMine] = useState<{ no: number; press: Press | null; joins?: { id: string; name: string } | null } | null>(null);
  const [said, setSaid] = useState<Said | null>(null);
  const [asking, setAsking] = useState(false);
  const offered = outside && moveIn && confirm !== null && movable(harness);

  const queryKey = ["terms", "move", sid] as const;
  const queryFn = ({ signal }: { signal?: AbortSignal }) => fetchTermMove(sid, signal);
  const { data: view, isPending } = useQuery({
    queryKey,
    queryFn,
    enabled: offered || mine !== null,
    staleTime: LOOK_MS / 2,
    retry: false,
    refetchInterval: ({ state }) => (state.data?.state === "moving" ? MOVING_MS : LOOK_MS),
  });

  const over = useCallback(
    (last: TermMoveLast | undefined, press: Press | null, joins: { id: string; name: string } | null) => {
      void qc.invalidateQueries({ queryKey: ["terms"], exact: true });
      void qc.invalidateQueries({ queryKey: LIVE_SESSIONS_KEY });
      if (last?.end !== "moved" || last.term === undefined) {
        setSaid(last ?? { end: "unsure" });
        return;
      }
      setSaid(null);
      // Somebody else's move, or one from before this page was loaded: the page now has "Open terminal".
      if (press === null) return;
      toast.ok("Moved. You can close the other window.");
      if (joins !== null) moveTo(qc, { session: sid }, joins).catch((e: unknown) => toast.err(`Not put in ${joins.name}: ${groupRefusal(e)}`));
      askFocus(last.term, press);
      navigate(buildHubUrl({ id: last.term }));
    },
    [navigate, qc, sid],
  );

  useEffect(() => {
    if (view === undefined) return;
    if (view.state === "moving") {
      if (view.no !== undefined && mine?.no !== view.no) setMine({ no: view.no, press: null });
      return;
    }
    if (mine === null) return;
    setMine(null);
    // A daemon that was started again meanwhile knows nothing of it.
    over(view.last?.no === mine.no ? view.last : undefined, mine.press, mine.joins ?? null);
  }, [view, mine, over]);

  // What was said is over: it was opened here after all, or it is not to be moved any more.
  const stale = said !== null && mine === null && (said.end === "stopped" ? open : !offered);
  useEffect(() => {
    if (stale) setSaid(null);
  }, [stale]);

  const move = async (press: Press, send: () => void): Promise<void> => {
    if (confirm === null) return;
    // What the button was drawn from may be ten seconds old.
    const now = await qc.fetchQuery({ queryKey, queryFn, staleTime: 0 });
    if (now.state === "moving") return;
    if (now.state !== "ready" || now.seen === undefined) {
      setSaid(nothing(now.state === "busy" ? "in_use" : now.why));
      return;
    }
    // In the window of a named group a session that never had a place joins it. Said here, since this page shows no window.
    const scope = scopeHere();
    const joins = scope !== null && "group" in scope ? await joinsWindow(qc, scope.group, sid) : null;
    const yes = await confirm({
      title: "Move this session here?",
      body: (
        <>
          <p>It stops in the other window and goes on here. Programs it started stop too.</p>
          {harness === "claude" ? <p>Text you typed there and did not send will be lost.</p> : null}
          {joins === null ? null : (
            <p>
              It joins the group <bdi>{joins.name}</bdi>.
            </p>
          )}
        </>
      ),
      confirmLabel: "Move here",
      danger: false,
    });
    if (!yes) return;
    const { look, own_theme } = withLook<Omit<LaunchBody, "cwd">>({ harness });
    send();
    const begun = await pressTermMove(sid, { seen: now.seen, look, own_theme });
    if (begun.state !== "moving" || begun.no === undefined) {
      setSaid(nothing(begun.why));
      return;
    }
    // An older look that is still on its way must not be taken for the end of the move.
    await qc.cancelQueries({ queryKey });
    qc.setQueryData(queryKey, begun);
    setMine({ no: begun.no, press, joins });
  };

  const onPress = (e: MouseEvent<HTMLButtonElement>): void => {
    if (asking || mine !== null) return;
    const press = pressOf(e, e.currentTarget);
    setSaid(null);
    setAsking(true);
    let sent = false;
    move(press, () => {
      sent = true;
    })
      .catch((err: unknown) => {
        // Never sent, or refused by the daemon: nothing began. No answer to it: nobody knows.
        const refused = !sent || (err instanceof TermsApiError && err.status < 500);
        setSaid(refused ? nothing() : { end: "unsure" });
      })
      .finally(() => setAsking(false));
  };

  if (said?.end === "stopped" && !open && mine === null) {
    return (
      <div className="kb-sp__move" role="status">
        <p className="kb-sp__busy" data-testid="move-said">
          {moveWords(said)}
        </p>
        <Link to={buildHubUrl({ launch: true, resume: sid })} className="kb-sp__go" data-testid="continue-in-terminal">
          Go on
        </Link>
      </div>
    );
  }
  const moving = mine !== null || (offered && view?.state === "moving");
  if (!offered && !moving) return <>{children}</>;
  const ready = view?.state === "ready";
  return (
    <div className="kb-sp__move" role={asking || moving || said !== null ? "status" : undefined}>
      {said !== null && !moving ? (
        <p className="kb-sp__busy" data-testid="move-said">
          {moveWords(said)}
        </p>
      ) : null}
      {ready || moving || asking ? (
        <button type="button" className="kb-sp__go" data-testid="move-here" aria-disabled={moving || undefined} onClick={onPress}>
          {moving ? "Moving…" : "Move here"}
        </button>
      ) : said !== null || isPending ? null : view?.state === "busy" ? (
        <p className="kb-sp__busy" data-testid="move-busy">
          Busy there. You can move it when it is done.
        </p>
      ) : (
        children
      )}
    </div>
  );
}
