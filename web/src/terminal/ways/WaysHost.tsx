// WAYS-BUTTON - the one host of the two actions in a terminal's pane. What is inside the pane asks it by context: a
// message of the conversation (`From here`), the More menu, the line above the prompt. The desktop terminal, the
// phone's and the conversation alone therefore have the same sheet and say the same.
//
// Offered for Claude Code and omp, for a session kb is sure of. Nothing is drawn for another tool.

import { useCallback, useEffect, useMemo, useRef, useState, type ReactElement, type ReactNode } from "react";
import { useNavigate } from "react-router-dom";
import type { Turn } from "../../api/generated/Turn";
import type { TermRow } from "../../api/terms";
import { usePhonePanel } from "../../hooks/useIsMobile";
import { toast } from "../../lib/toast";
import { openTerminal } from "../split/splitPage";
import { useTermRail } from "../rail/context";
import { FromHereContext, WaysHereContext, WaysMenuContext, type WaysHere, type WaysMenu } from "./context";
import { FromHereSheet, type SheetAt } from "./FromHereSheet";
import { WaysLineContext, type WaysLineFacts } from "./lineContext";
import { pressId, useWaysActs } from "./useWaysActs";
import { useWayStep, usePressed } from "./useWayStep";
import { NoWay } from "./waysApi";
import { earlierWay, hasWays, startLine } from "./waysModel";

export interface WaysHostProps {
  termId: string;
  harness: string;
  row: TermRow | undefined;
  sid: string | undefined;
  /** The session is only guessed. */
  presumed: boolean;
  /** What the terminal is called. */
  name?: string;
  children: ReactNode;
}

export function WaysHost({ termId, harness, row, sid, presumed, name, children }: WaysHostProps): ReactElement {
  const phone = usePhonePanel();
  const navigate = useNavigate();
  const { openReview } = useTermRail();
  const able = hasWays(harness) && row !== undefined && !row.pane_dead && !row.stale && row.ended === undefined;
  const offered = able && !presumed && sid !== undefined && sid !== "";
  const pressed = usePressed(termId);
  const mine = able ? pressed : null;
  const { step, pending } = useWayStep(termId, able ? row : undefined, mine);
  const acts = useWaysActs(termId, harness, row);
  const [at, setAt] = useState<SheetAt | null>(null);
  const openAt = useCallback((turn: Turn): void => setAt({ turn }), []);
  const openList = useCallback((): void => setAt("list"), []);
  const close = useCallback((): void => setAt(null), []);

  // The daemon tells of another act when there was one since, on another device.
  const own = mine !== null && step !== null && step.request !== mine.request ? null : mine;
  const request = step?.request ?? own?.request;
  const [sentRequest, setSent] = useState<string | null>(null);
  const { sent: tellSent } = acts;
  const onSent = useCallback((): void => {
    if (request === undefined) return;
    setSent(request);
    tellSent(request);
  }, [request, tellSent]);
  const over = mine !== null && step !== null && step.request === mine.request && step.state === "opened" && (!step.fresh || mine.act === "return");
  useEffect(() => {
    if (over && mine !== null) tellSent(mine.request);
  }, [over, mine, tellSent]);

  // The conversation says where the terminal went back by itself. It is not said twice in one pane.
  const [saying, setSaying] = useState(0);
  const saysIt = useCallback((): (() => void) => {
    setSaying((n) => n + 1);
    return () => setSaying((n) => n - 1);
  }, []);
  const origin = row?.origin;
  const here = useMemo<WaysHere | null>(
    () => (able ? { step, pending, origin, mine: own !== null && own.act === "back", saysIt } : null),
    [able, step, pending, origin, own, saysIt],
  );

  const line = able ? startLine(step, own, origin, sentRequest !== null && sentRequest === request, Date.now()) : null;
  const says = line?.says;
  const facts = useMemo<WaysLineFacts | null>(() => {
    if (line === null || request === undefined || (own === null && saying > 0 && !line.warns)) return null;
    return { termId, request, line, step, mine: own, acts, onSent };
    // The line is made anew by each render: its words say whether it changed.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [says, line?.put, line?.back, line?.warns, request, own, saying, termId, step, acts, onSent]);

  const earlier = able && facts === null ? earlierWay(row) : undefined;
  const switching = useRef<{ sid: string; request: string; on: boolean } | null>(null);
  const toEarlier = useCallback((): void => {
    if (earlier === undefined || switching.current?.on) return;
    const s = switching.current?.sid === earlier ? switching.current : { sid: earlier, request: pressId(), on: false };
    switching.current = s;
    s.on = true;
    void acts
      .returnTo(earlier, s.request)
      .then(
        () => {
          switching.current = null;
        },
        (e: unknown) => {
          const no = e instanceof NoWay ? e : null;
          const other = no?.term ?? null;
          toast.err(no?.message ?? "That did not work. Press again.", other === null ? undefined : { label: "Open", onClick: () => openTerminal(navigate, other) });
        },
      )
      .finally(() => {
        s.on = false;
      });
  }, [acts, earlier, navigate]);
  const menu = useMemo<WaysMenu | null>(
    () => (offered ? { openList, toEarlier: earlier === undefined ? null : toEarlier } : null),
    [offered, openList, earlier, toEarlier],
  );

  const inWay = origin?.by === "you" && (origin.kind === "way" || origin.kind === "back");
  return (
    <FromHereContext.Provider value={offered ? openAt : null}>
      <WaysHereContext.Provider value={here}>
        <WaysMenuContext.Provider value={menu}>
          <WaysLineContext.Provider value={facts}>{children}</WaysLineContext.Provider>
        </WaysMenuContext.Provider>
      </WaysHereContext.Provider>
      {at !== null && offered ? (
        <FromHereSheet
          at={at}
          sid={sid}
          harness={harness}
          {...(name ? { name } : {})}
          inWay={inWay}
          phone={phone}
          acts={acts}
          {...(openReview ? { onChanges: () => openReview(termId) } : {})}
          onClose={close}
        />
      ) : null}
    </FromHereContext.Provider>
  );
}
