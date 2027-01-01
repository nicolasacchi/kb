// @vitest-environment jsdom
//
// This browser as a device for push messages, against a stand-in for the browser's push machinery and for
// `/api/term-push`.
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { MemoryRouter, useLocation } from "react-router-dom";
import type { TermPushQuiet } from "../../api/generated/TermPushQuiet";
import type { TermPushQuietWrite } from "../../api/generated/TermPushQuietWrite";

const identity = vi.hoisted(() => ({ admitted: true }));
vi.mock("../../hooks/useArtifactHost", () => ({ useIdentity: () => ({ terminal_admitted: identity.admitted }) }));

import { LIVE_SESSIONS_KEY } from "../../lib/liveSessionsKey";
import { peekToasts } from "../../lib/toast";
import PushHost, { yours } from "./PushHost";
import { notePlaces } from "../notify/places";
import PushSection, { CANNOT, TEST_SAID, quietNow } from "./PushSection";
import { QuietReader } from "./QuietReader";
import { PUSH_KEY, deviceName, deviceZone, keepSubscribed, pushTells, readPush, registered } from "./device";
import { alwaysRings } from "./quietHours";

const KEY = btoa(String.fromCharCode(4, ...new Array<number>(64).fill(7))).replace(/\+/g, "-").replace(/\//g, "_").replace(/=+$/, "");
const keyBytes = Uint8Array.from([4, ...new Array<number>(64).fill(7)]);

interface Device {
  id: string;
  name: string;
  finished: boolean;
  created_unix: number;
  endpoint: string;
  zone?: string;
  always?: boolean;
}
let devices: Device[];
/** Undefined: a daemon that has no quiet hours yet. */
let quiet: TermPushQuiet | undefined;
let nextId: number;
let testReply: Record<string, unknown>;
let down: boolean;

class FakeSubscription {
  options: { applicationServerKey: ArrayBuffer };
  constructor(
    readonly endpoint: string,
    key: Uint8Array,
  ) {
    this.options = { applicationServerKey: key.slice().buffer as ArrayBuffer };
  }
  toJSON() {
    return { endpoint: this.endpoint, keys: { p256dh: "synthetic-p256dh", auth: "synthetic-auth" } };
  }
  async unsubscribe() {
    subscription = null;
    return true;
  }
}
let subscription: FakeSubscription | null;
let made: number;
let permission: NotificationPermission;
const workerListeners = new Set<(e: MessageEvent) => void>();

const worker = {
  pushManager: {
    getSubscription: async () => subscription,
    subscribe: async ({ applicationServerKey }: { applicationServerKey: Uint8Array }) => {
      made += 1;
      subscription = new FakeSubscription(`https://push.example.net/${made}`, applicationServerKey);
      return subscription;
    },
  },
};

beforeEach(() => {
  identity.admitted = true;
  devices = [];
  quiet = { rev: 0, on: false, from: 1380, to: 420, questions: false };
  nextId = 1;
  testReply = { outcome: "accepted" };
  down = false;
  subscription = null;
  made = 0;
  permission = "default";
  workerListeners.clear();
  localStorage.clear();
  vi.stubGlobal("isSecureContext", true);
  vi.stubGlobal("PushManager", class {});
  vi.stubGlobal(
    "Notification",
    class {
      static get permission() {
        return permission;
      }
      static async requestPermission() {
        if (permission === "default") permission = "granted";
        return permission;
      }
    },
  );
  Object.defineProperty(navigator, "serviceWorker", {
    configurable: true,
    value: {
      register: vi.fn(async () => worker),
      ready: Promise.resolve(worker),
      getRegistration: async () => worker,
      addEventListener: (_t: string, fn: (e: MessageEvent) => void) => workerListeners.add(fn),
      removeEventListener: (_t: string, fn: (e: MessageEvent) => void) => workerListeners.delete(fn),
    },
  });
  vi.stubGlobal(
    "fetch",
    vi.fn(async (url: string, init: RequestInit = {}) => {
      if (down) return new Response(null, { status: 503 });
      const path = new URL(url, "http://kb.test").pathname.replace("/api/term-push", "");
      const method = init.method ?? "GET";
      if (method === "GET") {
        const shown = devices.map(({ endpoint: _, ...d }) => d);
        return Response.json({ public_key: KEY, devices: shown, quiet });
      }
      if (method === "PUT" && path === "/quiet" && quiet !== undefined) {
        const seen = new Headers(init.headers).get("If-Match");
        if (seen !== `"${quiet.rev}"`) return new Response(null, { status: 412 });
        quiet = { ...(JSON.parse(String(init.body)) as TermPushQuietWrite), rev: quiet.rev + 1 };
        return Response.json(quiet);
      }
      if (path.endsWith("/test")) return Response.json(testReply);
      if (method === "POST") {
        const b = JSON.parse(String(init.body)) as Omit<Device, "id" | "created_unix">;
        // It refuses what it does not know.
        if (quiet === undefined && ("zone" in b || "always" in b)) return new Response(null, { status: 400 });
        const known = devices.find((d) => d.endpoint === b.endpoint);
        const d = { id: known?.id ?? `d_${nextId++}`, created_unix: 1_700_000_000, ...b };
        devices = [...devices.filter((x) => x.id !== d.id), d];
        return Response.json({ id: d.id });
      }
      const id = path.slice(1);
      const had = devices.some((d) => d.id === id);
      devices = devices.filter((d) => d.id !== id);
      return new Response(null, { status: had ? 204 : 404 });
    }),
  );
});
afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
  Reflect.deleteProperty(navigator, "serviceWorker");
});

function section() {
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  return render(
    <QueryClientProvider client={client}>
      <PushSection />
    </QueryClientProvider>,
  );
}
const box = (id = "settings-push-on"): HTMLInputElement => screen.getByTestId<HTMLInputElement>(id);
async function turnedOn(): Promise<void> {
  section();
  await waitFor(() => expect(box().disabled).toBe(false));
  fireEvent.click(box());
  await waitFor(() => expect(box().checked).toBe(true));
}

describe("PushSection", () => {
  it("one click subscribes with the daemon's key and registers; another takes both away", async () => {
    await turnedOn();
    expect(devices).toHaveLength(1);
    expect(devices[0].finished).toBe(false);
    expect(new Uint8Array(subscription!.options.applicationServerKey)).toEqual(keyBytes);
    expect(registered()?.id).toBe(devices[0].id);

    await waitFor(() => expect(box().disabled).toBe(false));
    fireEvent.click(box());
    await waitFor(() => expect(box().checked).toBe(false));
    expect(devices).toEqual([]);
    expect(subscription).toBeNull();
    expect(registered()).toBeNull();
  });

  it("the end of a turn is a second choice of the same device", async () => {
    await turnedOn();
    await waitFor(() => expect(box("settings-push-finished").disabled).toBe(false));
    fireEvent.click(box("settings-push-finished"));
    await waitFor(() => expect(box("settings-push-finished").checked).toBe(true));
    expect(devices.map((d) => d.finished)).toEqual([true]);
    expect(made).toBe(1);
  });

  it("a refusal of the browser registers nothing and is said", async () => {
    permission = "denied";
    section();
    await waitFor(() => expect(box().disabled).toBe(false));
    fireEvent.click(box());
    await waitFor(() => expect(screen.getByTestId("settings-push-said").textContent).toContain("blocks notifications"));
    expect(box().checked).toBe(false);
    expect(devices).toEqual([]);
  });

  it.each([
    [{ outcome: "accepted" }, TEST_SAID.accepted],
    [{ outcome: "refused", status: 403 }, `${TEST_SAID.refused} (403).`],
    [{ outcome: "unreachable" }, TEST_SAID.unreachable],
  ])("a test says what became of it: %j", async (reply, want) => {
    testReply = reply;
    await turnedOn();
    await waitFor(() => expect(box().disabled).toBe(false));
    fireEvent.click(screen.getByTestId("settings-push-test"));
    await waitFor(() => expect(screen.getByTestId("settings-push-said").textContent).toBe(want));
  });

  it("removed on another device: off here", async () => {
    localStorage.setItem(PUSH_KEY, JSON.stringify({ id: "d_gone", endpoint: "https://push.example.net/x", finished: true }));
    section();
    await waitFor(() => expect(registered()).toBeNull());
    expect(box().checked).toBe(false);
  });

  it("another device can be removed from here", async () => {
    devices = [{ id: "d_other", name: "Chrome on Android", finished: false, created_unix: 1_700_000_000, endpoint: "https://push.example.net/o" }];
    section();
    fireEvent.click(await screen.findByRole("button", { name: "Remove Chrome on Android" }));
    await waitFor(() => expect(screen.queryByTestId("settings-push-devices")).toBeNull());
    expect(devices).toEqual([]);
  });

  const idle = (id: string): Promise<void> => waitFor(() => expect(box(id).disabled).toBe(false));

  it("the quiet hours are set for every device, also from one that gets no messages", async () => {
    section();
    fireEvent.click(await screen.findByTestId("settings-quiet-on"));
    await waitFor(() => expect(box("settings-quiet-on").checked).toBe(true));
    expect(screen.getByTestId<HTMLSelectElement>("settings-quiet-from").value).toBe("1380");
    await idle("settings-quiet-to");
    fireEvent.change(screen.getByTestId("settings-quiet-to"), { target: { value: "450" } });
    await waitFor(() => expect(quiet?.to).toBe(450));
    await idle("settings-quiet-questions");
    fireEvent.click(box("settings-quiet-questions"));
    await waitFor(() => expect(quiet).toEqual({ rev: 3, on: true, from: 1380, to: 450, questions: true }));
    expect(devices).toEqual([]);
  });

  it("changed on another device meanwhile: it says so and shows what is there now", async () => {
    section();
    await screen.findByTestId("settings-quiet-on");
    quiet = { rev: 7, on: true, from: 1320, to: 360, questions: false };
    fireEvent.click(box("settings-quiet-on"));
    await waitFor(() => expect(screen.getByTestId("settings-push-said").textContent).toContain("Failed"));
    expect(screen.getByTestId<HTMLSelectElement>("settings-quiet-from").value).toBe("1320");
    expect(quiet.rev).toBe(7);
  });

  it("a device says its zone, and that it always rings", async () => {
    quiet = { rev: 1, on: true, from: 1380, to: 420, questions: false };
    await turnedOn();
    expect(devices[0]).toMatchObject({ zone: deviceZone(), always: false });
    await idle("settings-quiet-always");
    fireEvent.click(box("settings-quiet-always"));
    await waitFor(() => expect(devices[0].always).toBe(true));
    expect(alwaysRings()).toBe(true);
    expect(made).toBe(1);
    expect(quiet.rev).toBe(1);
  });

  it("a test in the quiet hours goes out and says that other messages wait", async () => {
    quiet = { rev: 1, on: true, from: 1380, to: 420, questions: false };
    testReply = { outcome: "accepted", quiet: true };
    await turnedOn();
    await idle("settings-push-on");
    fireEvent.click(screen.getByTestId("settings-push-test"));
    await waitFor(() => expect(screen.getByTestId("settings-push-said").textContent).toBe(TEST_SAID.accepted + quietNow(420)));
    expect(quietNow(420)).toContain("until 07:00");
  });

  it("a daemon without quiet hours gets a registration it knows, and none are offered", async () => {
    quiet = undefined;
    await turnedOn();
    expect(devices).toHaveLength(1);
    expect(screen.queryByTestId("settings-quiet")).toBeNull();
  });

  it("where it cannot work the switch is off and says why", () => {
    vi.stubGlobal("isSecureContext", false);
    section();
    expect(box().disabled).toBe(true);
    expect(screen.getByTestId("settings-push-caption").textContent).toContain(CANNOT.insecure);
  });
});

describe("keepSubscribed", () => {
  const mine = (zone: string | undefined = deviceZone()): void => {
    localStorage.setItem(PUSH_KEY, JSON.stringify({ id: "d_1", endpoint: "https://push.example.net/old", finished: true, zone }));
    devices = [{ id: "d_1", name: "x", finished: true, created_unix: 1, endpoint: "https://push.example.net/old" }];
    nextId = 2;
    permission = "granted";
  };

  it("does nothing on a device that is off", async () => {
    await keepSubscribed();
    expect(fetch).not.toHaveBeenCalled();
    expect(navigator.serviceWorker.register).not.toHaveBeenCalled();
  });

  it("a subscription that is still the same is left alone", async () => {
    mine();
    subscription = new FakeSubscription("https://push.example.net/old", keyBytes);
    await keepSubscribed();
    expect(fetch).not.toHaveBeenCalled();
  });

  it("in another time zone it is registered again, under its own id", async () => {
    mine("Synthetic/Elsewhere");
    subscription = new FakeSubscription("https://push.example.net/old", keyBytes);
    await keepSubscribed();
    expect(devices.map((d) => [d.id, d.zone, d.finished])).toEqual([["d_1", deviceZone(), true]]);
    expect(registered()?.zone).toBe(deviceZone());
    expect(made).toBe(0);
  });

  it("one the browser dropped is made again, with the same choice, and takes the old one's place", async () => {
    mine();
    await keepSubscribed();
    expect(devices.map((d) => [d.id, d.endpoint, d.finished])).toEqual([["d_2", "https://push.example.net/1", true]]);
    expect(registered()).toEqual({ id: "d_2", endpoint: "https://push.example.net/1", finished: true, zone: deviceZone() });
  });

  it("one the operator removed elsewhere is not brought back", async () => {
    mine();
    devices = [];
    await keepSubscribed();
    expect(devices).toEqual([]);
    expect(registered()).toBeNull();
  });

  it("without the daemon nothing is forgotten", async () => {
    mine();
    down = true;
    await keepSubscribed();
    expect(registered()?.id).toBe("d_1");
  });
});

describe("a device that the daemon no longer knows", () => {
  const mine = (id: string): void => localStorage.setItem(PUSH_KEY, JSON.stringify({ id, endpoint: "https://push.example.net/x", finished: true }));

  it("is off here without a look at Settings, so an open page speaks for itself again", async () => {
    mine("d_gone");
    expect(pushTells("asks")).toBe(true);
    render(
      <QueryClientProvider client={new QueryClient()}>
        <QuietReader />
      </QueryClientProvider>,
    );
    await waitFor(() => expect(pushTells("asks")).toBe(false));
  });

  it("is not one that was registered while the list was read, nor any while the daemon is away", async () => {
    mine("d_old");
    const reading = readPush();
    mine("d_new");
    await reading;
    expect(registered()?.id).toBe("d_new");
    down = true;
    await expect(readPush()).rejects.toThrow();
    expect(registered()?.id).toBe("d_new");
  });
});

describe("PushHost", () => {
  let at = "";
  function Where(): null {
    at = useLocation().pathname;
    return null;
  }
  const tap = (data: unknown): void =>
    act(() => {
      for (const fn of workerListeners) fn({ data } as MessageEvent);
    });

  it("a tapped notification goes to its terminal in the open page; other messages do nothing", () => {
    render(
      <MemoryRouter initialEntries={["/terminals"]}>
        <PushHost />
        <Where />
      </MemoryRouter>,
    );
    tap({ type: "something-else", term: "t9" });
    tap(null);
    expect(at).toBe("/terminals");
    tap({ type: "kb-open-terminal", term: "t1" });
    expect(at).toBe("/terminals/t1");
    tap({ type: "kb-open-terminal", term: null });
    expect(at).toBe("/terminals");
    tap({ type: "kb-open-terminal", term: null, review: true });
    expect(at).toBe("/terminals/_review");
  });

  it("a notification of a question that was answered since goes nowhere and says so", async () => {
    const qc = new QueryClient();
    const rows = [{ session_id: "s1", term: "t1", blocked: false }];
    qc.setQueryData(LIVE_SESSIONS_KEY, rows);
    vi.mocked(fetch).mockImplementation(async () => Response.json({ sessions: rows }));
    render(
      <QueryClientProvider client={qc}>
        <MemoryRouter initialEntries={["/terminals"]}>
          <PushHost />
          <Where />
        </MemoryRouter>
      </QueryClientProvider>,
    );
    tap({ type: "kb-open-terminal", term: "t1", kind: "asks" });
    await waitFor(() => expect(peekToasts().map((t) => t.msg)).toContain("Already answered."));
    expect(at).toBe("/terminals");
    // What finished is there to be looked at.
    tap({ type: "kb-open-terminal", term: "t1" });
    expect(at).toBe("/terminals/t1");
  });

  it("says whose window the terminal belongs in, and where it opens in a new one", () => {
    const G = "g_0123456789ab";
    notePlaces([
      { term: { id: "t1" }, project: "alpha", group: G },
      { term: { id: "t2" }, project: "alpha", group: null },
    ]);
    const asked = (path: string, term: string): unknown => {
      const postMessage = vi.fn();
      const { unmount } = render(
        <MemoryRouter initialEntries={[path]}>
          <PushHost />
        </MemoryRouter>,
      );
      for (const fn of workerListeners) fn({ data: { type: "kb-yours?", term }, ports: [{ postMessage }] } as unknown as MessageEvent);
      unmount();
      expect(postMessage).toHaveBeenCalledOnce();
      return postMessage.mock.calls[0][0];
    };
    const url = `/terminals/t1?group=${G}`;
    expect(asked(`/terminals/t7?group=${G}`, "t1")).toEqual({ fits: 1, url });
    expect(asked("/terminals?project=alpha", "t1")).toEqual({ fits: 2, url });
    expect(asked("/terminals/t7", "t1")).toEqual({ fits: 3, url });
    expect(asked("/terminals/t7?project=beta", "t1")).toEqual({ fits: 0, url });
    expect(asked("/terminals/t7?project=beta", "t2")).toEqual({ fits: 0, url: "/terminals/t2?project=alpha" });
    expect(asked("/terminals", "t9")).toBeNull();
    // On a phone a project is a filter of the one page.
    expect(yours("t1", { project: "beta" }, true)).toEqual({ fits: 3, url });
    notePlaces([]);
  });

  it("listens to nobody for a caller without terminals", () => {
    identity.admitted = false;
    render(
      <MemoryRouter>
        <PushHost />
      </MemoryRouter>,
    );
    expect(workerListeners.size).toBe(0);
  });
});

describe("deviceName", () => {
  const A = "Mozilla/5.0";
  it.each([
    [`${A} (Linux; Android 15; Pixel 9) AppleWebKit/537.36 Chrome/150.0 Mobile Safari/537.36`, "Chrome on Android"],
    [`${A} (iPhone; CPU iPhone OS 20_0 like Mac OS X) AppleWebKit/605 Version/20.0 Mobile Safari/604.1`, "Safari on iPhone"],
    [`${A} (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605 Version/20.0 Safari/605`, "Safari on Mac"],
    [`${A} (X11; Linux x86_64; rv:150.0) Gecko/20100101 Firefox/150.0`, "Firefox on Linux"],
    [`${A} (Windows NT 10.0) AppleWebKit/537.36 Chrome/150.0 Safari/537.36 Edg/150.0`, "Edge on Windows"],
    ["synthetic", "A browser"],
  ])("%s", (userAgent, want) => {
    expect(deviceName({ userAgent, maxTouchPoints: 0 } as Navigator)).toBe(want);
  });
});
