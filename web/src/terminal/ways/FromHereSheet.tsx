// WAYS-BUTTON - the sheet of the two actions at one of the person's messages: a small window on the desktop, the
// shared Sheet on the phone. `From an earlier message...` of the More menus opens it with the list of the last ones.
//
// The sheet has one shape. An action that is not possible stays in its place, greyed, and its second line says the ONE
// reason, in the daemon's words. A press does it: there is no second question. What it says is read again while it is
// open, by the events of the terminals (`["terms"]`), so an agent that stops makes the action possible there.
//
// The layer goes to the end of the page; React still hands its events to the components around it, so they stop here
// (as in `SaveAnswerSheet`).

import { useQuery } from "@tanstack/react-query";
import { useEffect, useMemo, useRef, useState, type MouseEvent, type ReactElement, type ReactNode, type SyntheticEvent } from "react";
import { Link } from "react-router-dom";
import { Sheet } from "@kb/ui/Sheet";
import type { TermWayPlan } from "../../api/generated/TermWayPlan";
import type { Turn } from "../../api/generated/Turn";
import { useConvTurns } from "../../hooks/useConvTurns";
import { FullscreenPortal } from "../FullscreenPortal";
import { focusOnOpen, pressOf } from "../focusIntent";
import { buildHubUrl } from "../hub/termHub";
import { pressId, type AtMessage, type WaysActs } from "./useWaysActs";
import { fetchWayPlan, NoWay } from "./waysApi";
import {
  firstLine,
  GO_BACK,
  isMine,
  messageText,
  moreView,
  NOT_SAVED,
  NOW_ROW,
  SAME_FILES,
  sheetView,
  SHOW_OLDER,
  TITLE_MESSAGE,
  TITLE_NOW,
  FROM_EARLIER,
  TRY_WAY,
  type WayAction,
} from "./waysModel";
import "./ways.css";

/** What the sheet is about: a message, the end of the conversation, or the list to choose from. */
export type SheetAt = { turn: Turn | null } | "list";

export interface FromHereSheetProps {
  at: SheetAt;
  sid: string;
  harness: string;
  /** What the conversation is called. */
  name?: string;
  /** This conversation is itself one that kb made. */
  inWay: boolean;
  phone: boolean;
  acts: WaysActs;
  /** Open the changes of this terminal; absent where the page has no place for them. */
  onChanges?: () => void;
  onClose(): void;
}

const PAGE = 5;
const stop = (e: SyntheticEvent): void => e.stopPropagation();

export function FromHereSheet(props: FromHereSheetProps): ReactElement {
  const { phone, onClose } = props;
  const [at, setAt] = useState<SheetAt>(props.at);
  const title = at === "list" ? FROM_EARLIER : at.turn === null ? TITLE_NOW : TITLE_MESSAGE;
  return (
    <Frame title={title} phone={phone} onClose={onClose}>
      {at === "list" ? (
        <Choose sid={props.sid} onChoose={(turn) => setAt({ turn })} onClose={onClose} />
      ) : (
        <Acts {...props} turn={at.turn} />
      )}
    </Frame>
  );
}

function Frame({ title, phone, onClose, children }: { title: string; phone: boolean; onClose(): void; children: ReactNode }): ReactElement {
  const dialog = useRef<HTMLDialogElement | null>(null);
  const closeRef = useRef(onClose);
  closeRef.current = onClose;
  useEffect(() => {
    if (phone) return;
    const opener = document.activeElement as HTMLElement | null;
    const el = dialog.current;
    if (el && !el.open) {
      if (typeof el.showModal === "function") el.showModal();
      else el.setAttribute("open", "");
    }
    const onCancel = (e: Event): void => {
      e.preventDefault();
      closeRef.current();
    };
    el?.addEventListener("cancel", onCancel);
    return () => {
      el?.removeEventListener("cancel", onCancel);
      if (opener?.isConnected) opener.focus({ preventScroll: true });
    };
  }, [phone]);
  return (
    <FullscreenPortal>
      <div
        className="kb-fromhere__layer"
        onKeyDown={stop}
        onPaste={stop}
        onPointerDown={stop}
        onMouseDown={stop}
        onMouseUp={stop}
        onClick={stop}
        onTouchStart={stop}
        onTouchMove={stop}
        onTouchEnd={stop}
      >
        {phone ? (
          <Sheet
            open
            slim
            peek="fit"
            full="fit"
            detent="peek"
            onDetentChange={(d) => {
              if (d === "closed") onClose();
            }}
            onClose={onClose}
            title={title}
            id="kb-from-here-sheet"
          >
            {children}
          </Sheet>
        ) : (
          <dialog ref={dialog} className="kb-fromhere__dialog" aria-labelledby="kb-from-here-title" data-testid="from-here-dialog">
            <h2 id="kb-from-here-title" className="kb-fromhere__title">
              {title}
            </h2>
            {children}
          </dialog>
        )}
      </div>
    </FullscreenPortal>
  );
}

function clock(ts: string | null): string {
  const d = ts === null ? new Date(Number.NaN) : new Date(ts);
  return Number.isNaN(d.getTime()) ? "" : d.toLocaleTimeString([], { hour: "2-digit", minute: "2-digit" });
}

/** The person's last messages, newest first, under the end of the conversation. */
function Choose({ sid, onChoose, onClose }: { sid: string; onChoose(turn: Turn | null): void; onClose(): void }): ReactElement {
  const turns = useConvTurns(sid, { enabled: true });
  const [wanted, setWanted] = useState(PAGE);
  const [busy, setBusy] = useState(false);
  const { value, loadOlder, loadedFrom } = turns;
  const mine = useMemo(() => {
    const left = new Set(value?.left?.ids);
    return (value?.windows ?? [])
      .flatMap((w) => w.turns)
      .filter((t) => isMine(t) && !left.has(t.id))
      .reverse();
  }, [value]);
  const older = loadedFrom !== undefined && loadedFrom > 0;
  // The page may hold fewer than it is asked for. Asked again only when the last answer brought older turns.
  const asked = useRef<number | undefined>(undefined);
  useEffect(() => {
    if (mine.length >= wanted || !older || busy || asked.current === loadedFrom) return;
    asked.current = loadedFrom;
    setBusy(true);
    void loadOlder()
      .catch(() => undefined)
      .finally(() => setBusy(false));
  }, [mine.length, wanted, older, busy, loadedFrom, loadOlder]);
  const reading = turns.query.isPending || busy;
  return (
    <div className="kb-fromhere" data-testid="from-here-list">
      <ul className="kb-fromhere__list">
        <li>
          <button type="button" className="kb-fromhere__pick" data-testid="from-here-now" onClick={() => onChoose(null)}>
            <span className="kb-fromhere__words">{NOW_ROW}</span>
          </button>
        </li>
        {mine.slice(0, wanted).map((t) => (
          <li key={t.id}>
            <button type="button" className="kb-fromhere__pick" data-testid="from-here-pick" data-turn-id={t.id} onClick={() => onChoose(t)}>
              <span className="kb-fromhere__words" dir="auto">
                {firstLine(messageText(t))}
              </span>
              <span className="kb-fromhere__time">{clock(t.ts)}</span>
            </button>
          </li>
        ))}
      </ul>
      {turns.query.isError ? <p className="kb-fromhere__text">Could not load the messages.</p> : null}
      {value?.captureGen === "" ? (
        <p className="kb-fromhere__text" data-testid="from-here-unsaved">
          {NOT_SAVED}
        </p>
      ) : null}
      <div className="kb-fromhere__foot">
        {older || mine.length > wanted ? (
          <button
            type="button"
            className="kb-fromhere__btn"
            data-testid="from-here-older"
            aria-disabled={reading ? true : undefined}
            onClick={() => {
              if (!reading) setWanted((n) => n + PAGE);
            }}
          >
            {SHOW_OLDER}
          </button>
        ) : null}
        <button type="button" className="kb-fromhere__btn kb-fromhere__btn--last" data-testid="from-here-cancel" onClick={onClose}>
          Cancel
        </button>
      </div>
    </div>
  );
}

interface Failed {
  words: string;
  term: string | null;
}

function Acts({ turn, sid, harness, name, inWay, acts, onChanges, onClose }: FromHereSheetProps & { turn: Turn | null }): ReactElement {
  const turnId = turn?.id ?? null;
  const q = useQuery<TermWayPlan>({
    queryKey: ["terms", "way-plan", sid, turnId],
    queryFn: ({ signal }) => fetchWayPlan(sid, turnId, signal),
    staleTime: 0,
    gcTime: 0,
    retry: false,
  });
  const plan = q.data ?? (q.isError ? null : undefined);
  const view = sheetView(plan, turn !== null);
  const more = moreView(plan, harness, inWay);
  // One press is one act: a second try of it says the same id.
  const [ids] = useState(() => ({ way: pressId(), back: pressId() }));
  const busyRef = useRef(false);
  const [busy, setBusy] = useState<"way" | "back" | null>(null);
  const [failed, setFailed] = useState<{ way?: Failed; back?: Failed }>({});
  const mounted = useRef(true);
  useEffect(() => {
    mounted.current = true;
    return () => {
      mounted.current = false;
    };
  }, []);

  const run = async (which: "way" | "back", act: () => Promise<void>): Promise<void> => {
    if (busyRef.current) return;
    busyRef.current = true;
    setBusy(which);
    setFailed({});
    try {
      await act();
      if (mounted.current) onClose();
    } catch (e) {
      const no = e instanceof NoWay ? e : null;
      if (mounted.current) setFailed({ [which]: { words: no?.message ?? "That did not work. Press again.", term: no?.term ?? null } });
      void q.refetch();
    } finally {
      busyRef.current = false;
      if (mounted.current) setBusy(null);
    }
  };
  const at: AtMessage = { sid, turn, ...(plan?.n === undefined ? {} : { n: plan.n }), ...(name ? { name } : {}) };
  const tryWay = (e: MouseEvent): void => {
    const by = pressOf(e);
    void run("way", () => acts.tryWay(at, ids.way, by));
  };
  const goBack = (): void => {
    if (turn !== null) void run("back", () => acts.goBack({ ...at, turn }, ids.back));
  };

  return (
    <div className="kb-fromhere" data-testid="from-here-sheet" aria-busy={busy !== null}>
      {turn === null ? null : (
        <p className="kb-fromhere__quote" dir="auto" data-testid="from-here-quote">
          {firstLine(messageText(turn))}
        </p>
      )}
      <Action id="way" label={TRY_WAY} action={view.way} failed={failed.way} busy={busy !== null} term={plan?.no_way?.term} onPress={tryWay} />
      {view.back === null ? null : (
        <Action id="back" label={GO_BACK} action={view.back} failed={failed.back} busy={busy !== null} term={plan?.no_back?.term} onPress={goBack} />
      )}
      <p className="kb-fromhere__text" data-testid="from-here-files">
        {SAME_FILES}
      </p>
      {view.notes.length === 0 ? null : (
        <div className="kb-fromhere__notes" data-testid="from-here-notes">
          {view.notes.map((n) => (
            <p key={n} className="kb-fromhere__text kb-fromhere__text--ink">
              {n}
            </p>
          ))}
        </div>
      )}
      {turn === null ? null : (
        <details className="kb-fromhere__more" data-testid="from-here-more">
          <summary>More</summary>
          {more.files === null ? null : (
            <>
              <p className="kb-fromhere__text">{more.files.says}</p>
              <ul className="kb-fromhere__files">
                {more.files.names.map((f) => (
                  <li key={f}>{f}</li>
                ))}
              </ul>
              {onChanges === undefined ? null : (
                <button
                  type="button"
                  className="kb-fromhere__btn"
                  data-testid="from-here-changes"
                  onClick={() => {
                    onClose();
                    onChanges();
                  }}
                >
                  See changes
                </button>
              )}
            </>
          )}
          {more.says.map((s) => (
            <p key={s} className="kb-fromhere__text">
              {s}
            </p>
          ))}
        </details>
      )}
      <div className="kb-fromhere__foot">
        <button type="button" className="kb-fromhere__btn kb-fromhere__btn--last" data-testid="from-here-cancel" onClick={onClose}>
          Cancel
        </button>
      </div>
    </div>
  );
}

function Action({
  id,
  label,
  action,
  failed,
  busy,
  term,
  onPress,
}: {
  id: "way" | "back";
  label: string;
  action: WayAction;
  failed: Failed | undefined;
  busy: boolean;
  term: string | undefined;
  onPress(e: MouseEvent): void;
}): ReactElement {
  const off = action.off || busy;
  const other = failed === undefined ? term : failed.term;
  const words = failed?.words ?? action.second;
  return (
    <div className="kb-fromhere__act" data-testid={`from-here-${id}`} {...(action.off ? { "data-off": "" } : {})}>
      {/* Greyed, not disabled: the keyboard and a screen reader still get to the reason. */}
      <button
        type="button"
        className="kb-fromhere__go"
        data-testid={`from-here-${id}-go`}
        aria-describedby={`kb-from-here-${id}`}
        aria-disabled={off ? true : undefined}
        onClick={(e) => {
          if (!off) onPress(e);
        }}
      >
        {label}
      </button>
      <div id={`kb-from-here-${id}`} className="kb-fromhere__says">
        <p className="kb-fromhere__text">{action.says}</p>
        <p
          className={`kb-fromhere__text kb-fromhere__second${action.off || failed ? " kb-fromhere__text--ink" : ""}`}
          data-testid={`from-here-${id}-second`}
          role={failed ? "alert" : undefined}
        >
          {words}
          {other ? (
            <>
              {" "}
              <Link className="kb-fromhere__open" to={buildHubUrl({ id: other })} data-testid={`from-here-${id}-open`} onClick={(e) => focusOnOpen(e, other)}>
                Open
              </Link>
            </>
          ) : null}
        </p>
      </div>
    </div>
  );
}
