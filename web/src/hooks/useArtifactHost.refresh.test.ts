// @vitest-environment jsdom
import { afterEach, describe, expect, it, vi } from "vitest";
import { renderHook, waitFor } from "@testing-library/react";
import { setDaemonBase } from "../api/base";

afterEach(() => {
  setDaemonBase("");
  vi.unstubAllGlobals();
  vi.resetModules();
});

const ok = (body: unknown) => Promise.resolve(new Response(JSON.stringify(body), { status: 200 }));

describe("refreshIdentity", () => {
  it("reads the PAGE origin even when the active daemon base is remote, and does not touch the cache", async () => {
    const f = vi.fn(() => ok({ build_sha: "pageorigin" }));
    vi.stubGlobal("fetch", f);
    vi.resetModules();
    const { setDaemonBase: set } = await import("../api/base");
    set("https://remote.example");
    const { refreshIdentity } = await import("./useArtifactHost");
    const id = await refreshIdentity();
    expect(id?.build_sha).toBe("pageorigin");
    expect(f).toHaveBeenCalledTimes(1);
    expect((f.mock.calls[0] as unknown[])[0]).toBe(`${window.location.origin}/api/identity`);
    // cache untouched: a consumer still loads through the (remote) active base
    const g = vi.fn(() => ok({ build_sha: "remote" }));
    vi.stubGlobal("fetch", g);
    const { useIdentity } = await import("./useArtifactHost");
    const h = renderHook(() => useIdentity());
    await waitFor(() => expect(h.result.current?.build_sha).toBe("remote"));
    expect(String((g.mock.calls[0] as unknown[])[0])).toContain("https://remote.example");
  });

  it("refreshes the shared cache only when the active base is same-origin", async () => {
    vi.stubGlobal("fetch", vi.fn(() => ok({ build_sha: "fresh" })));
    vi.resetModules();
    const { refreshIdentity, useIdentity } = await import("./useArtifactHost");
    await refreshIdentity();
    const g = vi.fn(() => ok({ build_sha: "other" }));
    vi.stubGlobal("fetch", g);
    const h = renderHook(() => useIdentity());
    await waitFor(() => expect(h.result.current?.build_sha).toBe("fresh"));
    expect(g).not.toHaveBeenCalled();
  });

  it("resolves null on a non-ok response and on a throw", async () => {
    vi.stubGlobal("fetch", vi.fn(() => Promise.resolve(new Response("x", { status: 502 }))));
    vi.resetModules();
    let m = await import("./useArtifactHost");
    expect(await m.refreshIdentity()).toBeNull();
    vi.stubGlobal("fetch", vi.fn(() => Promise.reject(new Error("down"))));
    vi.resetModules();
    m = await import("./useArtifactHost");
    expect(await m.refreshIdentity()).toBeNull();
  });
});
