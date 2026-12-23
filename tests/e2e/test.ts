// The suite's `test` for specs whose routes call `route.fetch()`, themselves or through `installFakeTerminal`.
import { test as base, type BrowserContext } from "@playwright/test";

export * from "@playwright/test";

/**
 * Let go of the route handlers that are still running. Closing a context drops its `route.fetch()` responses first,
 * so a handler answering one of the page's own periodic reads at that moment throws into a test that already passed.
 */
export async function endRoutes(context: BrowserContext): Promise<void> {
  await Promise.all(context.pages().map((p) => p.unrouteAll({ behavior: "ignoreErrors" })));
}

export const test = base.extend({
  page: async ({ page }, use) => {
    await use(page);
    await endRoutes(page.context());
  },
});
