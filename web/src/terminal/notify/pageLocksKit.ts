// Test kit: Web Locks as a browser gives them to the pages of one origin, and pages of kb that are elsewhere.

import { PAGE_LOCK, type KbPage } from "./windows";

export class FakeLocks {
  held: { name: string }[] = [];
  /** `query` never answers. */
  silent = false;

  async request(name: string, granted: () => Promise<unknown>): Promise<unknown> {
    await Promise.resolve();
    const lock = { name };
    this.held.push(lock);
    try {
      return await granted();
    } finally {
      this.held = this.held.filter((l) => l !== lock);
    }
  }

  async query(): Promise<{ held: { name: string }[]; pending: never[] }> {
    if (this.silent) return new Promise(() => undefined);
    return { held: [...this.held], pending: [] };
  }

  /** Another page of kb. Returns what closes it. */
  open(page: Partial<KbPage> & { id: string }): () => void {
    const lock = { name: PAGE_LOCK + JSON.stringify({ here: false, hub: false, terms: [], scope: "", covers: true, seen: false, turn: 1, ...page }) };
    this.held.push(lock);
    return () => {
      this.held = this.held.filter((l) => l !== lock);
    };
  }

  /** What the pages under test say of themselves. */
  pages(): KbPage[] {
    return this.held.map((l) => JSON.parse(l.name.slice(PAGE_LOCK.length)) as KbPage);
  }
}

/** Put them in the browser; returns what takes them out again. */
export function installLocks(locks: FakeLocks): () => void {
  Object.defineProperty(navigator, "locks", { configurable: true, value: locks });
  return () => {
    delete (navigator as unknown as Record<string, unknown>).locks;
  };
}

/** Let what was asked of the locks be answered. */
export const settle = (): Promise<void> => new Promise((resolve) => setTimeout(resolve, 0));
