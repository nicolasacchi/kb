import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { __resetErrorSink, reportClientError } from "./errorSink";
import {
  BEACON_URL,
  DEBOUNCE_MS,
  MAX_BEACONS,
  __resetBeacon,
  beacon,
  installClientErrorBeacon,
  pathOnly,
  uaFamily,
} from "./clientErrorBeacon";

describe("clientErrorBeacon (BPH-B2)", () => {
  const errSpy = vi.spyOn(console, "error").mockImplementation(() => {});
  let fetchMock: ReturnType<typeof vi.fn>;

  beforeEach(() => {
    fetchMock = vi.fn(() => Promise.resolve(new Response(null, { status: 204 })));
    vi.stubGlobal("fetch", fetchMock);
  });
  afterEach(() => {
    __resetBeacon();
    __resetErrorSink();
    errSpy.mockClear();
    vi.unstubAllGlobals();
  });

  it("posts a sink report once, as keepalive JSON to the same-origin route", () => {
    installClientErrorBeacon();
    reportClientError({ kind: "root", label: "shell", message: "boom", stack: "TypeError: boom\n    at f (a.js:1:2)" });
    expect(fetchMock).toHaveBeenCalledTimes(1);
    const [url, init] = fetchMock.mock.calls[0] as [string, RequestInit];
    expect(url).toBe(BEACON_URL);
    expect(init.method).toBe("POST");
    expect(init.keepalive).toBe(true);
    expect((init.headers as Record<string, string>)["content-type"]).toBe("application/json");
    const body = JSON.parse(init.body as string);
    expect(body).toMatchObject({ kind: "root", label: "shell", message: "boom", name: "TypeError" });
    expect(Object.keys(body).sort()).toEqual(
      ["build_sha", "kind", "label", "message", "name", "path", "stack", "ua_family"].sort(),
    );
  });

  it("installs once: a second install adds no second sink", () => {
    installClientErrorBeacon();
    installClientErrorBeacon();
    reportClientError({ kind: "window", label: "error", message: "x" });
    expect(fetchMock).toHaveBeenCalledTimes(1);
  });

  it("debounces by fingerprint within the window, resends after it", () => {
    const e = { kind: "window" as const, label: "error", message: "same", stack: "", path: "/", build: "b" };
    beacon({ ...e, at: 1_000 });
    beacon({ ...e, at: 1_000 + DEBOUNCE_MS - 1 });
    expect(fetchMock).toHaveBeenCalledTimes(1);
    beacon({ ...e, at: 1_000 + DEBOUNCE_MS });
    expect(fetchMock).toHaveBeenCalledTimes(2);
    beacon({ ...e, message: "different", at: 1_001 });
    expect(fetchMock).toHaveBeenCalledTimes(3);
  });

  it("sends at most MAX_BEACONS per page load", () => {
    for (let i = 0; i < MAX_BEACONS + 7; i++) {
      beacon({ kind: "window", label: "error", message: `m${i}`, stack: "", path: "/", build: "b", at: i });
    }
    expect(fetchMock).toHaveBeenCalledTimes(MAX_BEACONS);
  });

  it("never throws and never loops when fetch rejects or throws", async () => {
    installClientErrorBeacon();
    fetchMock.mockImplementation(() => Promise.reject(new Error("offline")));
    expect(() => reportClientError({ kind: "root", label: "a", message: "1" })).not.toThrow();
    fetchMock.mockImplementation(() => {
      throw new Error("sync boom");
    });
    expect(() => reportClientError({ kind: "root", label: "b", message: "2" })).not.toThrow();
    await Promise.resolve();
    await Promise.resolve();
    // The rejection was swallowed: the failures did not re-enter the sink.
    expect(fetchMock).toHaveBeenCalledTimes(2);
  });

  it("path is the pathname only, never a query string or hash", () => {
    expect(pathOnly("/search?q=private#frag")).toBe("/search");
    expect(pathOnly("/a/b#x")).toBe("/a/b");
    expect(pathOnly("/plain")).toBe("/plain");
    beacon({ kind: "window", label: "error", message: "m", stack: "", path: "/s?q=secret#h", build: "b", at: 1 });
    const body = JSON.parse((fetchMock.mock.calls[0] as [string, RequestInit])[1].body as string);
    expect(body.path).toBe("/s");
    expect(JSON.stringify(body)).not.toContain("secret");
  });

  it("reduces the user agent to a coarse family", () => {
    expect(uaFamily("Mozilla/5.0 Firefox/120.0")).toBe("firefox");
    expect(uaFamily("Mozilla/5.0 Chrome/120.0 Safari/537.36 Edg/120")).toBe("edge");
    expect(uaFamily("Mozilla/5.0 Chrome/120.0 Safari/537.36")).toBe("chrome");
    expect(uaFamily("Mozilla/5.0 Version/17 Safari/605.1")).toBe("safari");
    expect(uaFamily("curl/8")).toBe("other");
  });
});
