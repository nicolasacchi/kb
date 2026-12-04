import { describe, expect, it } from "vitest";
import { parseSharedParams, refusalSentence, SHARE_REASONS, withoutSharedParams } from "./sharedParams";

describe("parseSharedParams", () => {
  it.each([
    ["", null],
    ["?term=t1", null],
    ["?shared=ok", null],
    ["?shared=ok&n=1&k=", null],
    ["?shared=ok&k=has space", null],
    ["?shared=ok&k=../etc", null],
    ["?shared=nope&k=ab12", null],
    ["?shared=refused", null],
    ["?shared=refused&reason=because", null],
    ["?shared=ok&n=1&k=ab12cd34ef56", { state: "ok", ids: ["ab12cd34ef56"], of: null, skipped: null }],
    ["?shared=ok&n=2&k=aa11&k=bb22", { state: "ok", ids: ["aa11", "bb22"], of: null, skipped: null }],
    ["?shared=ok&n=2&k=aa11&k=aa11", { state: "ok", ids: ["aa11"], of: null, skipped: null }],
    ["?shared=ok&n=1&k=aa11&of=3", { state: "ok", ids: ["aa11"], of: 3, skipped: null }],
    ["?shared=ok&n=1&k=aa11&of=1", { state: "ok", ids: ["aa11"], of: null, skipped: null }],
    ["?shared=ok&n=1&k=aa11&of=zz", { state: "ok", ids: ["aa11"], of: null, skipped: null }],
    ["?shared=ok&k=aa11&k=%00bad", { state: "ok", ids: ["aa11"], of: null, skipped: null }],
    ["?shared=ok&n=1&k=aa11&of=2&skipped=too-large", { state: "ok", ids: ["aa11"], of: 2, skipped: "too-large" }],
    ["?shared=ok&n=1&k=aa11&of=2&skipped=zz", { state: "ok", ids: ["aa11"], of: 2, skipped: null }],
    ["?shared=refused&reason=quota&skipped=too-large", { state: "refused", reason: "quota" }],
    ["?shared=refused&reason=not-configured", { state: "refused", reason: "not-configured" }],
    ["shared=refused&reason=quota", { state: "refused", reason: "quota" }],
  ])("%s", (search, want) => {
    expect(parseSharedParams(search)).toEqual(want);
  });

  it("is total over every reason and refuses more ids than a request can carry", () => {
    for (const r of SHARE_REASONS) {
      expect(parseSharedParams(`?shared=refused&reason=${r}`)).toEqual({ state: "refused", reason: r });
      expect(refusalSentence(r).length).toBeGreaterThan(10);
    }
    const many = Array.from({ length: 51 }, (_, i) => `k=id${i}`).join("&");
    expect(parseSharedParams(`?shared=ok&${many}`)).toBeNull();
  });

  it("strips only the share params from a URL", () => {
    expect(withoutSharedParams("http://h/send-file?shared=ok&n=1&k=ab12&term=t1#x")).toBe("http://h/send-file?term=t1#x");
    expect(withoutSharedParams("http://h/send-file?shared=ok&n=1&k=ab12&of=2&skipped=too-large")).toBe("http://h/send-file");
    expect(withoutSharedParams("http://h/send-file?shared=refused&reason=quota")).toBe("http://h/send-file");
  });
});
