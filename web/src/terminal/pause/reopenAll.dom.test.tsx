// @vitest-environment jsdom
//
// The terminals a restart of the machine took: one button brings them back, one after the other, wherever the
// operator goes meanwhile.
import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const resumeTerm = vi.hoisted(() => vi.fn<(id: string) => Promise<{ advisory: string | null }>>());
vi.mock("../../api/pause", async (load) => ({ ...(await load<typeof import("../../api/pause")>()), resumeTerm }));

import { ResumeError } from "../../api/pause";
import { decodeTermRow } from "../../api/terms";
import { __resetToasts, peekToasts } from "../../lib/toast";
import { joinHub, type HubRow } from "../hub/termHub";
import { endedOf, resumeOf } from "./pauseTestKit";
import { RestartedGroup } from "./RestartedGroup";

const row = (id: string, sid: string | null): HubRow => {
  const resume = resumeOf(sid === null ? { available: false, unavailable: "no_sid", resume_sid: null } : { resume_sid: sid });
  const ended = endedOf({ reason: "host_restart", by: "host", resume });
  const term = decodeTermRow({ id, harness: "omp", cwd: "/w/a", stale: true, ended })!;
  return joinHub([term], [], { labels: {}, pins: new Set() })[0];
};
const onRemoveAll = vi.fn();
const mount = (rows: HubRow[]) =>
  render(
    <QueryClientProvider client={new QueryClient()}>
      <RestartedGroup rows={rows} busy={false} onRemoveAll={onRemoveAll}>
        {null}
      </RestartedGroup>
    </QueryClientProvider>,
  );
const asked = (): string[] => resumeTerm.mock.calls.map((c) => c[0]);

beforeEach(() => {
  resumeTerm.mockReset();
  onRemoveAll.mockReset();
  __resetToasts();
});
afterEach(cleanup);

describe("Reopen all", () => {
  it("counts those that can come back, takes them one at a time and goes on when the page is left", async () => {
    const answers: (() => void)[] = [];
    resumeTerm.mockImplementation(() => new Promise((done) => answers.push(() => done({ advisory: null }))));
    const page = mount([row("a", "s-a"), row("b", null), row("c", "s-c")]);
    const button = screen.getByTestId("hub-reopen-all");
    expect(button.textContent).toBe("Reopen all (2)");
    fireEvent.click(button);
    expect(asked()).toEqual(["a"]);
    expect(button.textContent).toBe("Reopening 0 of 2");
    expect((screen.getByTestId("hub-restarted-remove") as HTMLButtonElement).disabled).toBe(true);
    fireEvent.click(button);
    expect(asked()).toEqual(["a"]);

    page.unmount();
    await act(async () => answers[0]());
    await waitFor(() => expect(asked()).toEqual(["a", "c"]));
    await act(async () => answers[1]());
    await waitFor(() => expect(peekToasts().map((t) => t.msg)).toEqual(["Reopened 2 terminals"]));
  });

  it("one that is refused does not stop the rest, and the first reason is said", async () => {
    resumeTerm.mockImplementation(async (id) => {
      if (id === "a") throw new ResumeError(409, "cwd_missing", "cwd_missing", "gone");
      return { advisory: null };
    });
    mount([row("a", "s-a"), row("c", "s-c")]);
    fireEvent.click(screen.getByTestId("hub-reopen-all"));
    await waitFor(() =>
      expect(peekToasts().map((t) => [t.kind, t.msg])).toEqual([
        ["err", "Reopened 1 of 2. Could not resume: its folder no longer exists"],
      ]),
    );
    expect(asked()).toEqual(["a", "c"]);
  });

  it("with nothing to resume there is no such button; Remove all is still there", () => {
    mount([row("b", null)]);
    expect(screen.queryByTestId("hub-reopen-all")).toBeNull();
    fireEvent.click(screen.getByTestId("hub-restarted-remove"));
    expect(onRemoveAll).toHaveBeenCalledTimes(1);
  });
});
