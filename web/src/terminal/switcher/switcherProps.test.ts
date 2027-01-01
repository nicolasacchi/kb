import { describe, expect, expectTypeOf, it } from "vitest";
import type { ComponentProps } from "react";
import type { TermSwitcherProps } from "./switcherProps";

describe("TermSwitcherProps", () => {
  it("requires currentId and leaves iconOnly and sheet optional booleans", () => {
    expectTypeOf<TermSwitcherProps>().toHaveProperty("currentId").toEqualTypeOf<string | null>();
    expectTypeOf<TermSwitcherProps["iconOnly"]>().toEqualTypeOf<boolean | undefined>();
    expectTypeOf<TermSwitcherProps["sheet"]>().toEqualTypeOf<boolean | undefined>();
    const minimal: TermSwitcherProps = { currentId: "t1" };
    expect(minimal.iconOnly).toBeUndefined();
    expect(minimal.sheet).toBeUndefined();
  });

  it("is the prop type of TermSwitcher", () => {
    expectTypeOf<ComponentProps<typeof import("./TermSwitcher").default>>().toEqualTypeOf<TermSwitcherProps>();
  });
});
