// "Work in a separate copy" in the form of a new session: what a copy would be, whether it is ticked, and the copy
// that is made at the press of Start. The tick is for the folder it was set on. Ticked, a session never starts in
// that folder itself, also when the host stops saying that a copy can be made.

import { useEffect, useRef, useState } from "react";
import { useQuery } from "@tanstack/react-query";
import { plainFolder } from "../starts/newFolder";
import { CopyFailed, fetchPlan, makeOwnCopy, type CopyAsk, type TermCopyPlan, type TermOwnCopy } from "./copyApi";

const TYPING_MS = 300;

const same = (a: CopyAsk, b: CopyAsk): boolean => a.cwd === b.cwd && a.name === b.name;

/** A word nobody else says. */
export function newKey(): string {
  const bytes = new Uint8Array(16);
  crypto.getRandomValues(bytes);
  return Array.from(bytes, (b) => b.toString(16).padStart(2, "0")).join("");
}

export interface OwnCopy {
  /** The folder it is about. */
  cwd: string;
  /** The tick is shown. */
  offered: boolean;
  /** The host's helper knows no copies. */
  tooOld: boolean;
  on: boolean;
  setOn: (on: boolean) => void;
  name: string;
  setName: (name: string) => void;
  plan: TermCopyPlan | undefined;
  /** The copy that is there already, for a session that did not start in it. */
  made: TermOwnCopy | null;
  /** One is being made; `long`: it was not there at once. */
  making: "no" | "yes" | "long";
  make: (signal: AbortSignal) => Promise<TermOwnCopy & { cwd: string }>;
  reset: () => void;
}

/** `cwd`: the folder in the form, or empty while it is none, or none is asked for. */
export function useOwnCopy(cwd: string): OwnCopy {
  const [tick, setTick] = useState<string | null>(null);
  const [name, setName] = useState("");
  const [ask, setAsk] = useState<CopyAsk>({ cwd: "", name: "" });
  const [making, setMaking] = useState<OwnCopy["making"]>("no");
  const [made, setMade] = useState<{ ask: CopyAsk; copy: TermOwnCopy } | null>(null);
  const held = useRef<{ ask: CopyAsk; key: string } | null>(null);
  const plain = plainFolder(name);
  const now: CopyAsk = { cwd, name: plain };

  useEffect(() => {
    const t = setTimeout(() => setAsk((was) => (was.cwd === cwd && was.name === plain ? was : { cwd, name: plain })), TYPING_MS);
    return () => clearTimeout(t);
  }, [cwd, plain]);

  const { data } = useQuery({
    queryKey: ["term", "copy-plan", ask.cwd, ask.name] as const,
    queryFn: ({ signal }) => fetchPlan(ask, signal),
    enabled: ask.cwd !== "",
    staleTime: 0,
    gcTime: 60_000,
    retry: false,
    refetchOnWindowFocus: false,
    // Another name for the same folder: what was known stays on screen until it is answered.
    placeholderData: (was, q) => (q?.queryKey[2] === ask.cwd ? was : undefined),
  });
  const plan = cwd !== "" && ask.cwd === cwd ? data : undefined;
  const on = cwd !== "" && tick === cwd;

  const make = async (signal: AbortSignal): Promise<TermOwnCopy & { cwd: string }> => {
    if (held.current === null || !same(held.current.ask, now)) held.current = { ask: now, key: newKey() };
    const { key } = held.current;
    setMaking("yes");
    try {
      const copy = await makeOwnCopy(now, key, signal, () => setMaking("long"));
      setMade({ ask: now, copy });
      return copy;
    } catch (e) {
      // Only the host's own word that it failed makes the next press another copy. After a lost answer, or one that
      // was refused on the way (the sign-in ran out), it may still be made.
      if (!signal.aborted && e instanceof CopyFailed) held.current = null;
      throw e;
    } finally {
      setMaking("no");
    }
  };

  return {
    cwd,
    offered: plan?.state === "ready" || on,
    tooOld: plan?.state === "runner-too-old",
    on,
    setOn: (next) => setTick(next ? cwd : null),
    name,
    setName,
    plan: plan?.state === "ready" ? plan : undefined,
    made: made !== null && same(made.ask, now) ? made.copy : null,
    making,
    make,
    reset: () => {
      setTick(null);
      setName("");
      setMade(null);
      held.current = null;
    },
  };
}
