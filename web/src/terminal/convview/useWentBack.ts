// WAYS-BUTTON - the conversation stays where it is when its terminal goes back. The session is another one then, a
// copy that kb has not saved yet: without this the page would be empty until the first answer. The turns that both
// have are drawn from the earlier way, up to the chosen message; what the copy itself has comes after them. The same
// on every device that shows the terminal.
//
// Only while this view stays open: opened again, the copy's own capture says it all.

import { useContext, useEffect, useMemo, useRef, useState } from "react";
import type { WayPoint } from "../../api/generated/WayPoint";
import { useConvTurns } from "../../hooks/useConvTurns";
import { WaysHereContext } from "../ways/context";
import { cutBefore, idInCopy, joinCopy, leftBefore, leftInCopy, wentBackPoint } from "../ways/waysModel";
import type { ConvTurnsValue } from "./mergeTurns";

type ConvTurns = ReturnType<typeof useConvTurns>;

/** What the list keeps its place by when the end of the conversation goes. */
export interface WentBack {
  key: string;
  /** The first turn that went. */
  turnId: string;
  /** What a turn that stayed is called now. */
  renamed(id: string): string;
}

export function useWentBack(sid: string, harness: string, own: ConvTurns): { turns: ConvTurns; went: WentBack | null } {
  const ways = useContext(WaysHereContext);
  const step = ways?.step ?? null;
  const at = step !== null && step.act === "back" && step.state !== "failed" && step.session_id === sid ? step.turn_id : undefined;
  const request = step?.request ?? "";
  const from = step?.from_session_id;
  const unsaved = own.value === undefined || own.value.captureGen === "";
  // Once the copy is saved its turns are its own, but those above stay the ones that are on the page.
  const [begun, setBegun] = useState<string | null>(null);
  const need = at !== undefined && (unsaved || begun === request);
  const earlier = useConvTurns(need ? from : undefined, { enabled: need });
  // Back twice, before anything was sent: the earlier way is a copy without a capture as well, and its turns are those
  // of the conversation it was drawn from.
  const drawnFrom = useRef(new Map<string, string>());
  const root = from !== undefined && earlier.value?.captureGen === "" ? drawnFrom.current.get(from) : undefined;
  const rooted = useConvTurns(need ? root : undefined, { enabled: need && root !== undefined });
  const before = root === undefined ? earlier : rooted;
  const source = root ?? from;
  // What the chosen message is called there.
  const cutAt = at === undefined || source === undefined || source === from ? at : idInCopy(harness, at, source);

  const cut = useMemo(
    () => (need && cutAt !== undefined && before.value !== undefined ? cutBefore(before.value.windows.flatMap((w) => w.turns), cutAt, harness, sid) : null),
    [need, cutAt, before.value, harness, sid],
  );
  const applies = cut !== null && cut.length > 0;
  useEffect(() => {
    if (!applies) return;
    setBegun(request);
    if (source !== undefined) drawnFrom.current.set(sid, source);
  }, [applies, request, sid, source]);
  // The chosen message is further up than what is loaded.
  const { loadOlder, loadedFrom: top } = before;
  const [asked, setAsked] = useState<number | null>(null);
  const further = need && cut === null && before.value !== undefined && top !== undefined && top > 0 && asked !== top;
  useEffect(() => {
    if (!further || top === undefined) return;
    void loadOlder()
      .catch(() => undefined)
      .finally(() => setAsked(top));
  }, [further, top, loadOlder]);

  const origin = ways?.origin;
  // The browser that pressed says it above the prompt until the first message is sent.
  const quiet = ways?.mine === true;
  const joined = useMemo((): ConvTurns | null => {
    if (cut === null || cut.length === 0 || before.value === undefined || step === null) return null;
    const mine = own.value;
    const turns = [...joinCopy(cut, mine?.windows.flatMap((w) => w.turns) ?? [])];
    // Both number their turns, and not alike where something was left behind.
    const ofBefore = new Set(cut.filter((t) => turns.includes(t)).map((t) => t.ordinal));
    const last = cut.filter((t) => !t.sidechain).at(-1)?.id;
    const point: WayPoint[] = quiet ? [] : [wentBackPoint(step, origin, harness, last)];
    const points = mine?.ways ?? (point.length === 0 ? undefined : point);
    const all = before.value.windows.flatMap((w) => w.turns);
    const stays = cutAt === undefined ? before.value.left : leftBefore(before.value.left, all.slice(0, cut.length), cutAt);
    const left = mine?.left ?? leftInCopy(stays, harness, sid);
    const total = unsaved ? before.value.total - (countAll(before.value) - cut.length) : own.total;
    const loadedFrom = before.loadedFrom;
    const value: ConvTurnsValue = {
      total: Math.max(total, turns.length),
      captureGen: mine?.captureGen ?? "",
      windows: [{ from: loadedFrom ?? 0, to: turns[turns.length - 1].ordinal, turns }],
      ...(left === undefined ? {} : { left }),
      ...(points === undefined ? {} : { ways: points }),
    };
    return {
      ...own,
      value,
      query: mine === undefined ? before.query : own.query,
      total: value.total,
      loadedFrom,
      visibleCount: turns.filter((t) => !t.sidechain).length,
      loadOlder: before.loadOlder,
      loadThrough: before.loadThrough,
      loadFull: async (ordinal, o) => {
        const asks = ofBefore.has(ordinal) ? [before.loadFull(ordinal, o)] : [];
        if (own.turnsByOrdinal.has(ordinal) || asks.length === 0) asks.push(own.loadFull(ordinal, o));
        await Promise.all(asks);
      },
    };
    // `before` and `own` are new objects in each render; what is read of them is listed.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [cut, cutAt, before.value, before.loadedFrom, before.loadOlder, before.loadThrough, before.loadFull, own.value, own.query, own.total, own.loadFull, step, origin, quiet, harness, sid, unsaved]);

  // The step, or the turns of the earlier way, are not here yet: what is on the page stays for that moment.
  const last = useRef<{ sid: string; turns: ConvTurns } | null>(null);
  const waits = joined === null && unsaved && (ways?.pending === true || (need && (before.query.isPending || further)));
  const kept = waits && last.current !== null && last.current.sid !== sid ? last.current.turns : null;
  const turns = joined ?? kept ?? own;
  useEffect(() => {
    if (kept === null) last.current = { sid, turns };
  });

  const saysIt = ways?.saysIt;
  const says = joined !== null && !quiet;
  useEffect(() => (says && saysIt ? saysIt() : undefined), [says, saysIt]);

  const went = useMemo(
    (): WentBack | null => (joined === null || at === undefined ? null : { key: request, turnId: at, renamed: (id) => idInCopy(harness, id, sid) }),
    // eslint-disable-next-line react-hooks/exhaustive-deps
    [joined === null, at, request, harness, sid],
  );
  return { turns, went };
}

const countAll = (v: ConvTurnsValue): number => v.windows.reduce((n, w) => n + w.turns.length, 0);
