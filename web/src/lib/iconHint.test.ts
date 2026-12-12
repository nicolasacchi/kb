import { beforeEach, describe, expect, it, vi } from "vitest";

const info = vi.hoisted(() => vi.fn());
vi.mock("./toast", () => ({ toast: { info } }));

import { ICON_HINT_MESSAGE, showIconHint } from "./iconHint";

describe("showIconHint", () => {
  beforeEach(() => info.mockClear());

  it("raises one info toast with the constant message", () => {
    showIconHint();
    expect(info).toHaveBeenCalledTimes(1);
    expect(info).toHaveBeenCalledWith(ICON_HINT_MESSAGE);
    expect(ICON_HINT_MESSAGE.length).toBeGreaterThan(10);
  });
});
