import { useQuery } from "@tanstack/react-query";
import { fetchClientErrors, type ClientErrorEntry } from "../../api/client";

// BPH-B2 -- one quiet line on Settings -> Overview: how many browser errors
// this daemon heard about in the last hour, with an expander over the recent
// ring. Invariant #23: a bare TanStack query (staleTime Infinity) under the
// key ["client-errors"]; the SSE bridge invalidates it on `spa.error`
// (queryClient.ts). The server already scrubbed every field shown here.
// Every variant carries data-testid="client-errors": the desktop DOM golden skips it,
// because what it shows depends on what earlier specs left in the daemon's ring.

const HOUR_S = 3600;
const SHOWN = 20;

function clock(atUnix: number): string {
  return new Date(atUnix * 1000).toLocaleTimeString([], {
    hour: "2-digit",
    minute: "2-digit",
    hour12: false,
  });
}

/// "Browser errors: 3 in the last hour (last: root, 12:04)" or "Browser errors: none".
export function summarize(errors: ClientErrorEntry[], nowUnix: number): string {
  if (errors.length === 0) return "Browser errors: none";
  const recent = errors.filter((e) => e.at_unix >= nowUnix - HOUR_S).length;
  const last = errors[0]; // the route answers newest first
  const tail = `(last: ${last.kind}, ${clock(last.at_unix)})`;
  return recent === 0
    ? `Browser errors: none in the last hour ${tail}`
    : `Browser errors: ${recent} in the last hour ${tail}`;
}

export default function ClientErrorsLine() {
  const q = useQuery({
    queryKey: ["client-errors"],
    queryFn: ({ signal }) => fetchClientErrors(signal),
    staleTime: Infinity,
  });

  if (q.isError) {
    const msg = q.error instanceof Error ? q.error.message : String(q.error);
    return <div className="settings__hint" data-testid="client-errors">Browser errors: unavailable ({msg})</div>;
  }
  if (!q.data) return <div className="settings__hint" data-testid="client-errors">Browser errors: loading</div>;

  const errors = q.data.errors;
  const line = summarize(errors, Math.floor(Date.now() / 1000));
  if (errors.length === 0) return <div className="settings__hint" data-testid="client-errors">{line}</div>;
  return (
    <details className="settings__hint" aria-label="browser errors" data-testid="client-errors">
      <summary>{line}</summary>
      <ul>
        {errors.slice(0, SHOWN).map((e, i) => (
          <li key={`${e.fingerprint}-${e.at_unix}-${i}`}>
            {clock(e.at_unix)} {e.kind}
            {e.label ? `/${e.label}` : ""} x{e.count}
            {e.path ? ` ${e.path}` : ""}
            {e.build_sha ? ` @${e.build_sha}` : ""}
            {e.message ? `: ${e.message}` : ""}
          </li>
        ))}
      </ul>
    </details>
  );
}
