// @vitest-environment jsdom
import { afterEach, describe, expect, it } from "vitest";
import { PHONE_DIRECT_KEY, seedPhoneDirectFromUrl } from "./directSeed";

function at(path: string): void {
  window.history.replaceState(null, "", path);
}

afterEach(() => {
  window.localStorage.clear();
  at("/");
});

describe("seedPhoneDirectFromUrl", () => {
  it("?direct=0 stores the opt-out and strips only that param", () => {
    at("/sessions/abc?direct=0&kb=x#h");
    seedPhoneDirectFromUrl();
    expect(window.localStorage.getItem(PHONE_DIRECT_KEY)).toBe("0");
    expect(`${window.location.pathname}${window.location.search}${window.location.hash}`).toBe("/sessions/abc?kb=x#h");
  });

  it("?direct=1 clears a stored opt-out and strips the param", () => {
    window.localStorage.setItem(PHONE_DIRECT_KEY, "0");
    at("/sessions/abc?direct=1");
    seedPhoneDirectFromUrl();
    expect(window.localStorage.getItem(PHONE_DIRECT_KEY)).toBeNull();
    expect(window.location.search).toBe("");
  });

  it("no param leaves storage and the URL alone", () => {
    window.localStorage.setItem(PHONE_DIRECT_KEY, "0");
    at("/sessions/abc?kb=x");
    seedPhoneDirectFromUrl();
    expect(window.localStorage.getItem(PHONE_DIRECT_KEY)).toBe("0");
    expect(window.location.search).toBe("?kb=x");
  });

  it("an unknown value changes nothing in storage but is still stripped", () => {
    at("/sessions/abc?direct=maybe");
    seedPhoneDirectFromUrl();
    expect(window.localStorage.getItem(PHONE_DIRECT_KEY)).toBeNull();
    expect(window.location.search).toBe("");
  });
});
