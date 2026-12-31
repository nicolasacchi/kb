import { afterEach, describe, expect, it, vi } from "vitest";
import { NOTIFY_KEY, NOTIFY_SAYS_CACHE, NOTIFY_SAYS_KEY, NOTIFY_SAYS_URL, getNotifyPref, getNotifySays, setNotifyPref, setNotifySays } from "./notifyPref";

function mem() {
  const m = new Map<string, string>();
  return {
    getItem: (k: string) => m.get(k) ?? null,
    setItem: (k: string, v: string) => void m.set(k, v),
    removeItem: (k: string) => void m.delete(k),
  };
}
const boom = {
  getItem: () => {
    throw new Error("x");
  },
  setItem: () => {
    throw new Error("x");
  },
  removeItem: () => {
    throw new Error("x");
  },
};

describe("notifyPref", () => {
  it("defaults off and round-trips", () => {
    const s = mem();
    expect(getNotifyPref(s)).toBe(false);
    setNotifyPref(true, s);
    expect(s.getItem(NOTIFY_KEY)).toBe("1");
    expect(getNotifyPref(s)).toBe(true);
    setNotifyPref(false, s);
    expect(getNotifyPref(s)).toBe(false);
  });
  it("throwing or missing storage degrades to off", () => {
    expect(getNotifyPref(boom)).toBe(false);
    expect(() => setNotifyPref(true, boom)).not.toThrow();
    expect(getNotifyPref(null)).toBe(false);
  });
});

describe("what a notification says", () => {
  afterEach(() => vi.unstubAllGlobals());

  it("is everything unless less was chosen", () => {
    const s = mem();
    expect(getNotifySays(s)).toBe("name");
    setNotifySays("project", s);
    expect(getNotifySays(s)).toBe("project");
    setNotifySays("name", s);
    expect(s.getItem(NOTIFY_SAYS_KEY)).toBeNull();
    s.setItem(NOTIFY_SAYS_KEY, "a word of another version");
    expect(getNotifySays(s)).toBe("name");
    expect(getNotifySays(boom)).toBe("name");
    expect(() => setNotifySays("someone", boom)).not.toThrow();
  });

  it("is left where the service worker finds it", async () => {
    const put = vi.fn(async (_url: string, _said: Response) => undefined);
    const open = vi.fn(async (_name: string) => ({ put }));
    vi.stubGlobal("caches", { open });
    setNotifySays("someone", mem());
    await vi.waitFor(() => expect(put).toHaveBeenCalledTimes(1));
    expect(open).toHaveBeenCalledWith(NOTIFY_SAYS_CACHE);
    expect(put.mock.calls[0][0]).toBe(NOTIFY_SAYS_URL);
    expect(await put.mock.calls[0][1].text()).toBe("someone");
  });
});
