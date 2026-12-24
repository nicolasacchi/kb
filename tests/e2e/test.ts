// The suite's base `test`: every spec imports `test` (and `expect`) from here, not from
// "@playwright/test", so an UNCAUGHT page error fails the spec at teardown.
//
// Why (BPH-B3, 2026-12-22): a stale terminal row made `cwd.split` throw inside an app-wide
// notifier outside any error boundary; React unmounted the root and every page went blank,
// and no spec noticed because nothing asserted on page errors. A spec that merely looks
// green over a thrown exception is a spec that cannot catch that class of bug.
//
// How: an auto fixture listens to the BrowserContext's `weberror` event (every uncaught
// exception of every page of the context, popups included) and throws at teardown if any
// arrived. Contexts a spec builds itself through `browser.newContext()` are not covered; a
// spec that wants the guard there can call `watchContext(ctx, errs)`.
//
// Allowlist: PAGE_ERROR_ALLOWLIST is EMPTY by default. Add an entry only for a known-benign
// error that the product cannot sensibly avoid, narrowly matched (spec title and/or message),
// with the cause named in `why`. Never match broadly (/./, /Error/): that silences the guard.
import { test as base, expect, type BrowserContext } from "@playwright/test";

export * from "@playwright/test";

export interface PageErrorAllow {
  /** Matches the error message (and stack). */
  message: RegExp;
  /** Optional: only for a spec whose full title matches. */
  spec?: RegExp;
  /** Why this error is benign and cannot be fixed in the product. */
  why: string;
}

export const PAGE_ERROR_ALLOWLIST: readonly PageErrorAllow[] = [];

export function isAllowed(message: string, title: string, list: readonly PageErrorAllow[] = PAGE_ERROR_ALLOWLIST): boolean {
  return list.some((a) => a.message.test(message) && (a.spec === undefined || a.spec.test(title)));
}

/** Record every uncaught page exception of `ctx` into `into`. */
export function watchContext(ctx: BrowserContext, into: string[]): void {
  ctx.on("weberror", (we) => {
    const e = we.error();
    into.push(`${e.name}: ${e.message}${e.stack ? `\n${e.stack.split("\n").slice(0, 6).join("\n")}` : ""}`);
  });
}

/**
 * Let go of the route handlers that are still running. Closing a context drops its `route.fetch()` responses first,
 * so a handler answering one of the page's own periodic reads at that moment throws into a test that already passed.
 */
export async function endRoutes(context: BrowserContext): Promise<void> {
  await Promise.all(context.pages().map((p) => p.unrouteAll({ behavior: "ignoreErrors" })));
}

export const test = base.extend<{ uncaughtPageErrors: void }>({
  // Specs whose routes call `route.fetch()`, themselves or through `installFakeTerminal`: see endRoutes.
  page: async ({ page }, use) => {
    await use(page);
    await endRoutes(page.context());
  },
  uncaughtPageErrors: [
    async ({ context }, use, testInfo) => {
      const errs: string[] = [];
      watchContext(context, errs);
      await use();
      const bad = errs.filter((m) => !isAllowed(m, testInfo.titlePath.join(" ")));
      if (bad.length > 0) {
        throw new Error(`${bad.length} uncaught page error(s) (see tests/e2e/test.ts to allowlist a benign one):\n${bad.join("\n---\n")}`);
      }
    },
    { auto: true },
  ],
});
