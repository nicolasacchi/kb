// Test kit: an engine for the pool with nothing behind it. It keeps a log of what the pool asked of it.

import type { EngineKind, PooledEngine } from "./enginePool";

export class FakeEngine implements PooledEngine {
  readonly log: string[] = [];
  live = true;
  over = false;
  size = 0;
  /** The tap stopped sending. As with a real one, only then does a press change anything (`setComing`). */
  quiet = false;
  private early = false;
  disposed = false;

  constructor(
    readonly termId: string,
    readonly kind: EngineKind = "desktop",
  ) {}

  everLive(): boolean {
    return this.live;
  }
  ended(): boolean {
    return this.over;
  }
  bytes(): number {
    return this.size;
  }
  quietSocket(): boolean {
    return this.quiet;
  }
  setParked(parked: boolean): void {
    this.log.push(parked ? "park" : "unpark");
  }
  setComing(coming: boolean): void {
    if (coming ? !this.quiet : !this.early) return;
    this.early = coming;
    this.quiet = !coming;
    this.log.push(coming ? "unpark early" : "park again");
  }
  setHidden(hidden: boolean): void {
    this.log.push(hidden ? "hidden" : "visible");
  }
  sleep(): void {
    this.log.push("sleep");
  }
  wake(): void {
    this.log.push("wake");
  }
  nudge(): void {
    this.log.push("nudge");
  }
  setTheme(): void {
    this.log.push("theme");
  }
  dispose(): void {
    this.disposed = true;
    this.log.push("dispose");
  }
}

/** A fake that went live, with `over` laid on it. */
export function fakeEngine(termId: string, over: Partial<Pick<FakeEngine, "live" | "over" | "size" | "quiet">> & { kind?: EngineKind } = {}): FakeEngine {
  const { kind, ...rest } = over;
  return Object.assign(new FakeEngine(termId, kind), rest);
}
