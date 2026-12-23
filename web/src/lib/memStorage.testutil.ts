// Test helper: an in-memory Storage, stubbed over localStorage and sessionStorage.
// vitest's jsdom environment has no working storage global on current Node (see
// sse/transport.test.ts), so every jsdom suite that touches storage stubs it.
import { vi } from "vitest";

export class MemStorage implements Storage {
  private m = new Map<string, string>();
  get length(): number {
    return this.m.size;
  }
  clear(): void {
    this.m.clear();
  }
  getItem(k: string): string | null {
    return this.m.get(k) ?? null;
  }
  key(i: number): string | null {
    return Array.from(this.m.keys())[i] ?? null;
  }
  removeItem(k: string): void {
    this.m.delete(k);
  }
  setItem(k: string, v: string): void {
    this.m.set(k, v);
  }
}

/// Install fresh in-memory local and session storage. Pair with `vi.unstubAllGlobals()`.
export function installMemStorage(): { local: MemStorage; session: MemStorage } {
  const local = new MemStorage();
  const session = new MemStorage();
  vi.stubGlobal("localStorage", local);
  vi.stubGlobal("sessionStorage", session);
  return { local, session };
}
