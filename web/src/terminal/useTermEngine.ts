// A panel's hold on its terminal's engine: take the kept one (or a new one) while mounted, give it
// back when it leaves, and re-render on what the engine says.

import { useCallback, useLayoutEffect, useRef, useState, useSyncExternalStore, type RefObject } from "react";
import type { Terminal } from "@xterm/xterm";
import { IDLE_FACTS, TermEngine, type EngineFacts, type EngineView } from "./engine";
import { acquireEngine, closeOpenTerminal, peekEngine, releaseEngine, type EngineKind } from "./enginePool";

export interface HeldEngine {
  /** Null before the first commit of a new terminal, and once the panel has left. */
  engineRef: RefObject<TermEngine | null>;
  /** The Terminal now, for handlers: `facts.term` is the one of the last render. */
  termRef: RefObject<Terminal | null>;
  facts: EngineFacts;
  /** Disconnect when the panel leaves, instead of keeping the terminal open. */
  closeOnLeave: () => void;
  /** Disconnect now. */
  close: () => void;
}

const NOTHING = (): void => undefined;

/**
 * `kind` counts on mount only: a panel that crosses the phone breakpoint keeps its terminal and its
 * connection. `view` must keep its identity.
 */
export function useTermEngine(termId: string, kind: EngineKind, view: EngineView): HeldEngine {
  // A kept terminal is known in the first render, which so shows it as it is, not as a first connect.
  const [kept] = useState(() => peekEngine<TermEngine>(termId, kind));
  const engineRef = useRef<TermEngine | null>(kept);
  const [termRef] = useState<RefObject<Terminal | null>>(() => ({
    get current() {
      return engineRef.current?.term ?? null;
    },
  }));
  const closing = useRef(false);
  const closeRef = useRef<() => void>(NOTHING);

  // A layout effect: the terminal is in the panel's box before the first paint, and out of it before
  // the box goes away.
  useLayoutEffect(() => {
    const { engine, token, listed } = acquireEngine(termId, kind, () => new TermEngine(termId, kind));
    engineRef.current = engine;
    closeRef.current = listed ? () => closeOpenTerminal(termId) : () => engine.dispose();
    engine.attach(view);
    return () => {
      engineRef.current = null;
      if (closing.current) closeRef.current();
      else engine.detach(view);
      // After a close there is nothing left to release.
      releaseEngine(termId, token);
      closeRef.current = NOTHING;
      closing.current = false;
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [termId]);

  const subscribe = useCallback(
    (fn: () => void) => engineRef.current?.subscribe(fn) ?? NOTHING,
    // eslint-disable-next-line react-hooks/exhaustive-deps
    [termId],
  );
  const facts = useSyncExternalStore(subscribe, () => engineRef.current?.getState() ?? IDLE_FACTS);

  return {
    engineRef,
    termRef,
    facts,
    closeOnLeave: useCallback(() => {
      closing.current = true;
    }, []),
    close: useCallback(() => closeRef.current(), []),
  };
}
