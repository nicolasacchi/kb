// @vitest-environment jsdom
//
// A refused save on the Config tab: the daemon's reason is shown as an error and the edit stays in the
// form, so the operator can revert it or make the change on the host.
import { afterEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import DaemonConfig from "./DaemonConfig";

vi.mock("../../hooks/useKbs", () => ({
  useKbs: () => ({ data: [{ name: "notes", kind: "documents" }, { name: "sessions", kind: "sessions" }] }),
}));

const CONFIG = {
  daemon: { name: "kb" },
  server: {
    addr: "127.0.0.1:4000",
    mdns: false,
    artifact_host_suffix: ".artifacts.localhost",
    parent_origin: "http://localhost:4000",
    trusted_proxies: [],
    rate_limit: null,
  },
  ui: {},
  indexer: {},
  share: {},
  defaults: { disable_embedder_fallback: false },
  kb: {},
};

function reply(status: number, body: unknown) {
  return new Response(JSON.stringify(body), {
    status,
    headers: { "Content-Type": status < 400 ? "application/json" : "application/problem+json" },
  });
}

afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
});

describe("DaemonConfig", () => {
  it("lists every corpus under what it holds, and one not saved yet under Documents", async () => {
    vi.stubGlobal(
      "fetch",
      vi.fn(async (url: string | URL) =>
        String(url).endsWith("/api/config")
          ? reply(200, {
              config: {
                ...CONFIG,
                kb: Object.fromEntries(
                  ["added", "notes", "sessions"].map((n) => [n, { path: `/srv/${n}`, skip_patterns: [], ui: {}, templates: {} }]),
                ),
              },
              config_path: "/srv/kb/kb.toml",
              env_present: {},
              embedding_models: [],
            })
          : reply(200, { started_at: "2026-01-01T00:00:00Z" }),
      ),
    );
    render(<DaemonConfig />);
    const section = await screen.findByRole("region", { name: "knowledge bases" });
    const shown = Array.from(section.querySelectorAll(".settings__group, .cfg__kb-name")).map((e) => e.textContent);
    expect(shown).toEqual(["Documents", "added", "notes", "Sessions", "sessions"]);
  });

  it("shows why a locked setting was not saved and keeps the edit", async () => {
    vi.stubGlobal(
      "fetch",
      vi.fn(async (url: string | URL, init?: RequestInit) => {
        if (init?.method === "PUT") {
          return reply(403, {
            type: "urn:kb:errors:config-locked",
            title: "Forbidden",
            detail: "this caller may not change `server.parent_origin`. Edit kb.toml on the daemon's host",
          });
        }
        if (String(url).endsWith("/api/config")) {
          return reply(200, {
            config: CONFIG,
            config_path: "/srv/kb/kb.toml",
            env_present: {},
            embedding_models: [],
          });
        }
        return reply(200, { started_at: "2026-01-01T00:00:00Z" });
      }),
    );
    render(<DaemonConfig />);
    fireEvent.change(await screen.findByLabelText("parent origin"), {
      target: { value: "https://kb.example.com" },
    });
    fireEvent.click(screen.getByText("Save changes"));

    const alert = await screen.findByRole("alert");
    expect(alert.textContent).toBe(
      "Not saved: this caller may not change `server.parent_origin`. Edit kb.toml on the daemon's host",
    );
    expect((screen.getByLabelText("parent origin") as HTMLInputElement).value).toBe("https://kb.example.com");
  });
});
