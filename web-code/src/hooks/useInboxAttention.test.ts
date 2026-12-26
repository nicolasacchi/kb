// The other tests of the places that show this count mock the hook, so only
// this one sees what it reads from the cached body. Same probe idiom as
// `useReviewMutationsAdmitted.test.ts`.

import { createElement as h } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { useInboxAttention } from "./useInboxAttention";
import { unifiedInboxKey } from "./useUnifiedInbox";

function Probe() {
  return h("p", null, String(useInboxAttention()));
}

function shown(body?: object): string {
  const client = new QueryClient();
  if (body) client.setQueryData(unifiedInboxKey(), body);
  try {
    return renderToStaticMarkup(h(QueryClientProvider, { client }, h(Probe)));
  } finally {
    client.clear();
  }
}

describe("useInboxAttention", () => {
  const lists = { reviews: [{}, {}], annotations: [{}], kb: { available: false, desk: null } };

  it("counts what the lists leave out", () => {
    const totals = { reviews_total: 51, annotations_total: 60 };
    expect(shown({ ...lists, ...totals })).toBe("<p>111</p>");
  });

  it("counts the lists when an older daemon sends no totals", () => {
    expect(shown(lists)).toBe("<p>3</p>");
  });

  it("is unknown until the inbox is loaded", () => {
    expect(shown()).toBe("<p>null</p>");
  });
});
