// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, expect, it } from "vitest";
import { stubDialog } from "../terminal/files/filesTab.testkit";
import ConfirmProvider, { useConfirm } from "./ConfirmProvider";

function Ask({ cancelLabel }: { cancelLabel?: string }) {
  const confirm = useConfirm();
  return (
    <button type="button" onClick={() => void confirm({ title: "Delete it?", body: "It goes.", cancelLabel })}>
      Ask
    </button>
  );
}
beforeEach(stubDialog);
afterEach(cleanup);

it("the way out has the caller's words, or Cancel", () => {
  const first = render(
    <ConfirmProvider>
      <Ask cancelLabel="Keep it" />
    </ConfirmProvider>,
  );
  fireEvent.click(screen.getByText("Ask"));
  expect(screen.getByRole("button", { name: "Keep it" })).toBeTruthy();
  expect(screen.queryByRole("button", { name: "Cancel" })).toBeNull();
  first.unmount();
  render(
    <ConfirmProvider>
      <Ask />
    </ConfirmProvider>,
  );
  fireEvent.click(screen.getByText("Ask"));
  expect(screen.getByRole("button", { name: "Cancel" })).toBeTruthy();
});
