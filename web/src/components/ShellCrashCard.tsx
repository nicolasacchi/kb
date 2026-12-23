import { useState } from "react";
import { buildSha, describeThrown, formatErrorDetails } from "../lib/errorSink";
import { exitSafeMode, isAutoSafeMode, isSafeMode, resetLocalSettings, setSafeMode } from "../lib/safeMode";

// BPH-A1 - the last-resort card: what the operator sees instead of a blank page.
//
// Self-contained on purpose. It is the fallback of the top-level boundary in main.tsx,
// OUTSIDE the router, the query client and every provider, so it uses no hooks beyond
// local state, no query, no link component, and inline styles with literal colours (a
// token sheet that failed to load must not make it unreadable). Every recovery is an
// in-page button: the installed phone app has no address bar.
//
// The same card exists as static DOM in index.html (the boot guard) for failures before
// React exists; keep the button set in step with web/index.html.

// The crash card must read with no token sheet loaded, so its palette is literal (each line is a reasoned ratchet opt-out).
const INK = "#e8e6df"; // kb-literal: no token sheet may be assumed here
const PANEL = "#1d1e22"; // kb-literal: no token sheet may be assumed here
const RULE = "#3a3b40"; // kb-literal: no token sheet may be assumed here
const PAGE = "#16171a"; // kb-literal: no token sheet may be assumed here

const SMALL = "13px/1.4 system-ui, sans-serif";

const box = {
  maxWidth: 560,
  margin: "10vh auto 0",
  padding: "20px",
  font: "16px/1.45 system-ui, sans-serif",
  color: INK,
  background: PANEL,
  border: `1px solid ${RULE}`,
  borderRadius: 8,
} as const;
const btn = {
  minHeight: 44,
  padding: "0 14px",
  margin: "6px 8px 0 0",
  font: "inherit",
  color: PAGE,
  background: INK,
  border: 0,
  borderRadius: 6,
  cursor: "pointer",
} as const;
const pre = {
  maxHeight: 160,
  overflow: "auto",
  padding: 8,
  font: "12px/1.4 ui-monospace, monospace",
  whiteSpace: "pre-wrap",
  background: PAGE,
  borderRadius: 4,
} as const;

function reload() {
  try {
    window.location.reload();
  } catch {
    // nothing else to do
  }
}

export default function ShellCrashCard({ error, label = "shell" }: { error: unknown; label?: string }) {
  const { message, stack } = describeThrown(error);
  const [confirmReset, setConfirmReset] = useState(false);
  const [copied, setCopied] = useState<"idle" | "ok" | "manual">("idle");
  const safe = isSafeMode();
  const details = formatErrorDetails({
    kind: "root",
    label,
    message,
    stack,
    path: typeof window === "undefined" ? "" : window.location.pathname,
    build: buildSha(),
  });
  return (
    <div style={{ background: PAGE, minHeight: "100vh", padding: 12, boxSizing: "border-box" }}>
      <div role="alert" style={box} data-testid="shell-crash-card">
        <h1 style={{ font: "600 20px/1.3 system-ui, sans-serif", margin: "0 0 8px" }}>kb stopped working</h1>
        <p style={{ margin: "0 0 8px" }}>
          Something in the page failed and could not recover. Your data is safe; this is only the page.
        </p>
        <pre style={pre} data-testid="crash-message">
          {message || "Unknown error"}
        </pre>
        <p style={{ margin: "8px 0", font: SMALL, opacity: 0.8 }}>Build {buildSha()}</p>
        {safe && (
          <p style={{ margin: "8px 0" }} data-testid="crash-safe-note">
            {isAutoSafeMode()
              ? "Safe mode was turned on automatically after repeated crashes. Reload to continue in it."
              : "Safe mode is on."}
          </p>
        )}
        <div>
          <button type="button" style={btn} onClick={reload}>
            Reload
          </button>
          {safe ? (
            <button type="button" style={btn} onClick={exitSafeMode}>
              Exit safe mode
            </button>
          ) : (
            <button
              type="button"
              style={btn}
              onClick={() => {
                setSafeMode(true);
                reload();
              }}
            >
              Reload in safe mode
            </button>
          )}
          <button
            type="button"
            style={btn}
            onClick={() => {
              if (!confirmReset) {
                setConfirmReset(true);
                return;
              }
              resetLocalSettings();
              reload();
            }}
          >
            {confirmReset ? "Tap again: erase local settings" : "Reset local settings"}
          </button>
          <button
            type="button"
            style={btn}
            onClick={() => {
              const clip = typeof navigator === "undefined" ? undefined : navigator.clipboard;
              if (!clip) {
                setCopied("manual");
                return;
              }
              clip.writeText(details).then(
                () => setCopied("ok"),
                () => setCopied("manual"),
              );
            }}
          >
            {copied === "ok" ? "Copied" : "Copy details"}
          </button>
        </div>
        {confirmReset && (
          <p style={{ margin: "8px 0", font: SMALL }}>
            This clears theme, density, terminal labels and pins stored in this browser. The server keeps nothing of them.
          </p>
        )}
        {copied === "manual" && (
          <textarea readOnly style={{ ...pre, width: "100%", boxSizing: "border-box", marginTop: 8, color: INK }} value={details} />
        )}
      </div>
    </div>
  );
}
