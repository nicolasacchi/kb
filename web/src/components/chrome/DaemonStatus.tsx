import { createContext, useContext, useEffect, useMemo, useReducer, useRef, useState, type ReactNode } from "react";
import { Link } from "react-router-dom";
import { fetchCrossStats, type CrossStats } from "../../api/client";
import { useIdentity } from "../../hooks/useArtifactHost";
import { sse } from "../../api/sse";
import { Icon } from "@kb/ui/icons";
import { IconBtn } from "@kb/ui/IconBtn";
import { useDaemonStatus } from "../../hooks/useDaemonStatus";
import DaemonDetail from "../DaemonDetail";

// OL-L1 — the footer status bar folded into ONE indicator in the Spine's right
// slot: a dot + a short text label (never hue-only) that opens a popover with
// everything the bar used to print (daemon name, artifact/kb counts, request
// rate, embedder-degraded, identity warnings, the per-route extra slot). The
// `metrics.tick` SSE subscription moved here unchanged. The hardcoded key-hint
// chips are gone: the `?` sheet teaches keys.
type StatusExtraCtx = { extra: ReactNode; setExtra: (n: ReactNode) => void };

const StatusBarContext = createContext<StatusExtraCtx>({
  extra: null,
  // eslint-disable-next-line @typescript-eslint/no-empty-function
  setExtra: () => {},
});

export function StatusBarProvider({ children }: { children: ReactNode }) {
  const [extra, setExtra] = useState<ReactNode>(null);
  const value = useMemo(() => ({ extra, setExtra }), [extra]);
  return <StatusBarContext.Provider value={value}>{children}</StatusBarContext.Provider>;
}

/// Routes call `useStatusExtra(<some node>)` once on mount to populate
/// the daemon-status popover's per-route slot; it clears on unmount automatically.
export function useStatusExtra(node: ReactNode) {
  const { setExtra } = useContext(StatusBarContext);
  useEffect(() => {
    setExtra(node);
    return () => setExtra(null);
  }, [node, setExtra]);
}

function plural(n: number, noun: string): string {
  return `${n} ${noun}${n === 1 ? "" : "s"}`;
}

/// A rate older than this no longer counts as activity.
const TICK_FRESH_MS = 5_000;

export default function DaemonStatus({ warnings }: { warnings: string[] }) {
  const identity = useIdentity();
  const fleet = useDaemonStatus();
  const [stats, setStats] = useState<CrossStats | null>(null);
  // Unreachable only once the probe has actually failed -- not during the
  // first fetch, which would paint a warning dot on every cold load.
  const [probeFailed, setProbeFailed] = useState(false);
  const { extra } = useContext(StatusBarContext);
  // S1 — request rate from the metrics.tick SSE (1Hz). Drives the
  // "active" pulse class when > 0 requests/sec; status label flips
  // from "idle" → "active" so the operator sees real throughput.
  // The tick's arrival time is a ref: it only ages the rate, and as state it
  // would re-render this control every second with nothing new to show. The
  // first tick after a pause does render: the label may have aged to "idle"
  // meanwhile, and the rate itself may be the one already held.
  const [reqRate, setReqRate] = useState<number | null>(null);
  const lastTickAt = useRef<number | null>(null);
  const [, tickResumed] = useReducer((n: number) => n + 1, 0);
  // v0.16 Q-track — embedder subprocess health from metrics.tick. When
  // degraded, semantic search has fallen back to keyword-only; surface it
  // so the reader/operator isn't silently getting worse results.
  const [embedderDegraded, setEmbedderDegraded] = useState(false);
  const [embedderRespawns, setEmbedderRespawns] = useState(0);

  useEffect(() => {
    const ctl = new AbortController();
    fetchCrossStats(ctl.signal)
      .then(setStats)
      .catch(() => {
        if (!ctl.signal.aborted) setProbeFailed(true);
      });
    return () => ctl.abort();
  }, []);

  // metrics.tick fires every second from the daemon's spawn_metrics_ticker.
  // Payload: { requests_total, requests_last_sec, storage_channel_depth,
  // storage_channel_capacity, routes, embedder_degraded,
  // embedder_respawn_count }. The embedder_* fields are absent on
  // pre-v0.16 daemons → defaults keep the indicator hidden.
  //
  // This control is mounted in every tab, so in a hidden one it drops the
  // subscription: with no reader left the tick is not posted to the tab at all,
  // and the first tick after it is shown again refreshes the label.
  useEffect(() => {
    let off: (() => void) | null = null;
    const follow = () => {
      const shown = document.visibilityState !== "hidden";
      if (shown && !off) {
        off = sse.subscribeEvent("metrics.tick", (payload) => {
          const now = Date.now();
          if (lastTickAt.current === null || now - lastTickAt.current >= TICK_FRESH_MS) tickResumed();
          lastTickAt.current = now;
          const r = payload.requests_last_sec;
          if (typeof r === "number") setReqRate(r);
          const deg = payload.embedder_degraded;
          if (typeof deg === "boolean") setEmbedderDegraded(deg);
          const rs = payload.embedder_respawn_count;
          if (typeof rs === "number") setEmbedderRespawns(rs);
        });
      } else if (!shown && off) {
        off();
        off = null;
      }
    };
    follow();
    document.addEventListener("visibilitychange", follow);
    return () => {
      document.removeEventListener("visibilitychange", follow);
      off?.();
    };
  }, []);

  const totalDocs = stats?.total_docs ?? 0;
  const kbCount = identity?.kbs.length ?? stats?.kbs.length ?? 0;
  const daemonName = identity?.name ?? stats?.daemon.name ?? "daemon";
  const reachable = stats !== null || identity !== null || !probeFailed;
  // "active" if the last tick reported >0 requests AND fired recently.
  const active = reqRate !== null && reqRate > 0
    && lastTickAt.current !== null && Date.now() - lastTickAt.current < TICK_FRESH_MS;
  const statusLabel = !reachable
    ? "unreachable"
    : active
      ? `active · ${reqRate}/s`
      : "idle";
  // Short, fixed-width-ish word for the button itself: the right slot is
  // right-aligned, so a label whose width tracks the request rate would shift
  // every neighbour once a second.
  // A problem says what it is: `word` on the button, `detail` in its name and
  // tooltip. It does not flicker with the rate, so its word may be wider.
  const problems: { word: string; detail: string }[] = [];
  if (fleet.openErrors > 0) {
    const n = plural(fleet.openErrors, "error");
    problems.push({ word: n, detail: `${n} while indexing` });
  }
  if (warnings.length > 0) {
    problems.push({
      word: plural(warnings.length, "warning"),
      detail: plural(warnings.length, "environment warning"),
    });
  }
  if (embedderDegraded) {
    problems.push({ word: "limited search", detail: "search by meaning is down" });
  }
  const hasWarn = problems.length > 0;
  const details = problems.map((p) => p.detail).join(", ");
  const short = !reachable
    ? "offline"
    : problems.length > 1
      ? plural(problems.length, "problem")
      : (problems[0]?.word ?? (active ? "active" : "idle"));
  const dotClass = !reachable || hasWarn ? "is-warn" : active ? "is-active" : "";

  const [open, setOpen] = useState(false);
  const wrapRef = useRef<HTMLDivElement>(null);
  const btnRef = useRef<HTMLButtonElement>(null);
  useEffect(() => {
    if (!open) return;
    const onDown = (e: MouseEvent) => {
      if (!wrapRef.current?.contains(e.target as Node)) setOpen(false);
    };
    // Esc closes and hands focus back to the trigger (the Menu contract; the surface here carries the
    // `DaemonDetail` dialog, which a Menu's item list cannot hold).
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") {
        setOpen(false);
        btnRef.current?.focus();
      }
    };
    document.addEventListener("mousedown", onDown);
    document.addEventListener("keydown", onKey);
    return () => {
      document.removeEventListener("mousedown", onDown);
      document.removeEventListener("keydown", onKey);
    };
  }, [open]);

  return (
    <div className="kb-statusind" ref={wrapRef}>
      <IconBtn
        ref={btnRef}
        className="kb-ibtn kb-statusind__btn"
        label={`daemon status ${short}${hasWarn ? `; ${details}` : ""}; click for detail`}
        titleText={`${daemonName}: ${reachable && hasWarn ? details : statusLabel}`}
        attrs={{ "data-kb-act": "daemon-status" }}
        aria-haspopup="dialog"
        aria-expanded={open}
        onClick={() => setOpen((o) => !o)}
        icon={
          <>
            <span className={`kb-status-pulse ${dotClass}`} aria-hidden="true" />
            <span className={`kb-statusind__label${hasWarn ? " is-problem" : ""}`}>{short}</span>
          </>
        }
      />
      {open && (
        <div className="kb-statusind__pop" role="dialog" aria-label="daemon status">
          <div className="kb-status-cell">
            <span className={`kb-status-pulse ${dotClass}`} aria-hidden="true" />
            <span className="kb-status-daemon">{daemonName}</span>
            <span className="kb-status-mute">{statusLabel}</span>
          </div>
          <div className="kb-status-counts">
            {totalDocs.toLocaleString()} artifacts · {kbCount} kb
            {kbCount === 1 ? "" : "s"}
          </div>
          {fleet.openErrors > 0 && (
            <div className="kb-status-warn" role="status">
              <Icon.Warn /> {plural(fleet.openErrors, "error")} while indexing.{" "}
              <Link to="/settings#errors" onClick={() => setOpen(false)}>
                See {fleet.openErrors === 1 ? "it" : "them"}
              </Link>
            </div>
          )}
          {warnings.length > 0 && (
            <div className="kb-status-warn" role="status">
              <Icon.Warn /> {plural(warnings.length, "warning")}
              <ul className="kb-statusind__warnlist">
                {warnings.map((w, i) => (
                  <li key={i}>{w}</li>
                ))}
              </ul>
            </div>
          )}
          {embedderDegraded && (
            <div className="kb-status-warn" role="status">
              <Icon.Warn />{" "}
              {embedderRespawns > 0
                ? `embedder degraded: it did not come back after ${plural(embedderRespawns, "restart")}. Search finds by keyword only.`
                : "embedder degraded: its process is down. Search finds by keyword only."}
            </div>
          )}
          {/* What the bottom-right StatusPill showed on desktop: per-daemon
              rows (phase, open errors, in-flight, open comments) and the
              fleet metrics (req/s, storage queue depth, per-route p50/p95).
              Mounted only while open: opening it adds one more metrics.tick
              subscriber (the stream itself is already running for this
              component's own subscription). */}
          <div className="kb-statusind__detail">
            <DaemonDetail />
          </div>
          {extra && <div className="kb-status-extra">{extra}</div>}
        </div>
      )}
    </div>
  );
}
