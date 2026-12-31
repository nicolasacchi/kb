// Test kit: a terminal session with no socket behind it. It has every public method of the real one, and
// the type check says so: a method the engine starts to call fails here, not half way through a test.

import type { SessionState, TermSession } from "./session";

const CONNECTING: SessionState = {
  phase: "connecting",
  epoch: null,
  applied: 0,
  resets: 0,
  gaps: 0,
  attempt: 0,
  caption: "",
  exitCode: null,
  blockedReason: null,
};

export class FakeTermSession implements Pick<TermSession, keyof TermSession> {
  getState(): SessionState {
    return CONNECTING;
  }
  start(): void {}
  kick(): void {}
  nudge(): void {}
  setHidden(_hidden: boolean): void {}
  setParked(_parked: boolean): void {}
  setComing(_coming: boolean): void {}
  isQuiet(): boolean {
    return false;
  }
  loadHistory(): void {}
  historyCleared(): void {}
  release(): void {}
  dispose(): void {}
  sendInput(_data: string | Uint8Array, _held?: boolean): boolean {
    return true;
  }
  typedArrived(): Promise<boolean> | null {
    return null;
  }
  rejoinFull(): void {}
  block(): void {}
}
