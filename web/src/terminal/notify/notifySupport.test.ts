import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { __resetNotifySupport, markNotifyConstructorBroken, notifySupport } from "./notifySupport";

const ANDROID_CHROME =
  "Mozilla/5.0 (Linux; Android 14; Pixel 8) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/130.0.0.0 Mobile Safari/537.36";
const ANDROID_FIREFOX = "Mozilla/5.0 (Android 14; Mobile; rv:131.0) Gecko/131.0 Firefox/131.0";

function ua(v: string) {
  vi.stubGlobal("navigator", { userAgent: v });
}

beforeEach(() => __resetNotifySupport());
afterEach(() => vi.unstubAllGlobals());

describe("notifySupport", () => {
  it("no Notification global -> unsupported", () => {
    vi.stubGlobal("Notification", undefined);
    expect(notifySupport()).toBe("unsupported");
  });
  it("Android Chrome (the constructor throws 'Illegal constructor') -> needs-sw, without constructing", () => {
    const ctor = vi.fn(() => {
      throw new TypeError("Illegal constructor");
    });
    vi.stubGlobal("Notification", Object.assign(ctor, { permission: "granted" }));
    ua(ANDROID_CHROME);
    expect(notifySupport()).toBe("needs-sw");
    expect(ctor).not.toHaveBeenCalled();
  });
  it("desktop and Android Firefox -> ok", () => {
    vi.stubGlobal("Notification", { permission: "default" });
    ua("Mozilla/5.0 (X11; Linux x86_64) Chrome/130.0.0.0 Safari/537.36");
    expect(notifySupport()).toBe("ok");
    __resetNotifySupport();
    ua(ANDROID_FIREFOX);
    expect(notifySupport()).toBe("ok");
  });
  it("the static answer is memoised per page load", () => {
    vi.stubGlobal("Notification", { permission: "default" });
    ua("Mozilla/5.0 (X11; Linux x86_64) Chrome/130.0.0.0");
    expect(notifySupport()).toBe("ok");
    ua(ANDROID_CHROME);
    expect(notifySupport()).toBe("ok");
  });
  it("a constructor failure seen at runtime demotes ok to needs-sw", () => {
    vi.stubGlobal("Notification", { permission: "granted" });
    ua("Mozilla/5.0 (X11; Linux x86_64) Chrome/130.0.0.0");
    expect(notifySupport()).toBe("ok");
    markNotifyConstructorBroken();
    expect(notifySupport()).toBe("needs-sw");
  });
});
