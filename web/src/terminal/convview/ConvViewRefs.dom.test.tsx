// @vitest-environment jsdom
// CVREFS - the Conversation view's file and commit link lists follow
// `session.captured` through the real SSE invalidation bridge (#23), and only
// while a view is mounted. A two-hook harness stands in for ConvView, which
// mounts exactly these hooks with enabled=true; the real hooks, the real app
// query client and the real bridge run, with only the SSE facade and fetch
// faked.

import { act } from "react";
import { QueryClientProvider } from "@tanstack/react-query";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;

type EventCb = (payload: Record<string, unknown>, daemonUrl: string) => void;
const listeners = new Map<string, Set<EventCb>>();

vi.mock("../../api/sse", () => ({
  sse: {
    subscribeEvent: (type: string, fn: EventCb) => {
      let set = listeners.get(type);
      if (!set) {
        set = new Set();
        listeners.set(type, set);
      }
      set.add(fn);
      return () => set!.delete(fn);
    },
    onResync: () => () => {},
    subscribe: () => () => {},
  },
}));

function emit(type: string, payload: Record<string, unknown> = {}) {
  listeners.get(type)?.forEach((fn) => fn(payload, "http://daemon"));
}

import { queryClient, startSseInvalidationBridge } from "../../api/queryClient";
import { useSessionCommits, useSessionFiles } from "../../hooks/useSessionRefs";

function Harness({ sid }: { sid: string }) {
  const files = useSessionFiles(sid, true);
  const commits = useSessionCommits(sid, true);
  return (
    <div>
      {(files.data ?? []).map((f) => (
        <a key={f.path} data-file={f.path}>
          {f.path}
        </a>
      ))}
      {(commits.data ?? []).map((c) => (
        <a key={c.sha} data-commit={c.sha}>
          {c.sha}
        </a>
      ))}
    </div>
  );
}

let filesAnswer: Array<{ path: string }> = [];
let fetchMock: ReturnType<typeof vi.fn>;
let root: Root | null = null;
let host: HTMLElement | null = null;
let teardown: () => void;

const flush = () => act(async () => { await new Promise<void>((r) => setTimeout(r, 20)); });

beforeEach(() => {
  filesAnswer = [];
  fetchMock = vi.fn(async (u: unknown) => ({
    ok: true,
    status: 200,
    json: async () => (String(u).endsWith("/files") ? { files: filesAnswer } : { commits: [] }),
  }));
  vi.stubGlobal("fetch", fetchMock);
  teardown = startSseInvalidationBridge();
});

afterEach(() => {
  teardown();
  listeners.clear();
  act(() => root?.unmount());
  root = null;
  host?.remove();
  host = null;
  queryClient.clear();
  vi.unstubAllGlobals();
});

function mount(sid: string) {
  host = document.createElement("div");
  document.body.appendChild(host);
  root = createRoot(host);
  act(() => {
    root!.render(
      <QueryClientProvider client={queryClient}>
        <Harness sid={sid} />
      </QueryClientProvider>,
    );
  });
}

describe("Conversation view refs follow session.captured", () => {
  it("a mounted view shows a file made after first open, without a remount", async () => {
    mount("s1");
    await flush();
    expect(host!.querySelector("[data-file]")).toBeNull();

    filesAnswer = [{ path: "src/new.rs" }];
    emit("session.captured", { kb: "demo", session_id: "s1" });
    await flush();
    expect(host!.querySelector('[data-file="src/new.rs"]')).not.toBeNull();
  });

  it("a capture for another session does not refetch this view", async () => {
    mount("s1");
    await flush();
    const before = fetchMock.mock.calls.length;
    emit("session.captured", { kb: "demo", session_id: "other" });
    await flush();
    expect(fetchMock.mock.calls.length).toBe(before);
  });

  it("with nothing mounted a captured event fetches nothing", async () => {
    queryClient.setQueryData(["sessions", "files", "s1"], []);
    queryClient.setQueryData(["sessions", "commits", "s1"], []);
    emit("session.captured", { kb: "demo", session_id: "s1" });
    await flush();
    expect(fetchMock).not.toHaveBeenCalled();
    expect(queryClient.getQueryState(["sessions", "files", "s1"])?.isInvalidated).toBe(true);
  });
});
